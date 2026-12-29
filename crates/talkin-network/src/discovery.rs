use crate::{attach, wire, Interface, Link, CONNECT_TIMEOUT, PORT};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Socket, Type};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream, UdpSocket},
    task::JoinSet,
    time::{sleep_until, timeout, Instant},
};
use uuid::Uuid;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 47, 21);
pub const MAX_KNOWN_PEERS: usize = 16;
const INITIAL_WAIT: Duration = Duration::from_secs(2);
const MAX_WAIT: Duration = Duration::from_secs(60);

struct Hint {
    ip: Ipv4Addr,
    next: Instant,
    wait: Duration,
}

impl Hint {
    fn new(ip: Ipv4Addr, now: Instant) -> Self {
        Self {
            ip,
            next: now + INITIAL_WAIT,
            wait: INITIAL_WAIT,
        }
    }

    fn advance(&mut self, now: Instant) -> bool {
        let tcp = self.wait > INITIAL_WAIT;
        self.next = now + self.wait;
        self.wait = (self.wait * 2).min(MAX_WAIT);
        tcp
    }

    fn due(
        &self,
        now: Instant,
        active: &Active,
        busy: &HashSet<Ipv4Addr>,
        probing: &HashSet<Ipv4Addr>,
    ) -> bool {
        self.next <= now
            && !active.values().any(|ip| *ip == self.ip)
            && !busy.contains(&self.ip)
            && !probing.contains(&self.ip)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Beacon {
    talkin: u16,
    id: Uuid,
    port: u16,
    first: bool,
}

impl Beacon {
    fn parse(bytes: &[u8], local: Uuid) -> Option<Self> {
        let b: Self = serde_json::from_slice(bytes).ok()?;
        (b.talkin == wire::VERSION && b.port == PORT && b.id != local && !b.id.is_nil())
            .then_some(b)
    }
}

#[cfg(windows)]
fn constrain(socket: &Socket, index: u32) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, WSAGetLastError, IPPROTO_IP, IP_ADD_IFLIST, IP_IFLIST,
    };
    for (option, value) in [(IP_IFLIST, 1u32), (IP_ADD_IFLIST, index)] {
        // SAFETY: socket and the DWORD argument remain live during setsockopt.
        if unsafe {
            setsockopt(
                socket.as_raw_socket() as _,
                IPPROTO_IP,
                option,
                (&value as *const u32).cast(),
                4,
            )
        } != 0
        {
            // SAFETY: reading the calling thread's last Winsock error requires no arguments.
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn constrain(socket: &Socket, index: u32) -> io::Result<()> {
    socket.bind_device_by_index_v4(std::num::NonZeroU32::new(index))
}

struct Attempt {
    next: Instant,
    delay: u64,
}
impl Attempt {
    fn start(&mut self, now: Instant) -> bool {
        if now < self.next {
            return false;
        }
        self.next = now + Duration::from_secs(self.delay);
        self.delay = (self.delay * 2).min(10);
        true
    }
}

enum Origin {
    Discovery,
    Hint,
}
type Pending = (Origin, Ipv4Addr, io::Result<(Uuid, TcpStream)>);
type Active = HashMap<Uuid, Ipv4Addr>;
pub(crate) type Validate = dyn Fn() -> io::Result<()> + Send + Sync;
pub struct Discovery {
    lan: Interface,
    validate: Arc<Validate>,
    id: Uuid,
    listener: TcpListener,
    rx: UdpSocket,
    tx: UdpSocket,
    next: Instant,
    first: bool,
    multicast: bool,
    fallback: Instant,
    pending: JoinSet<Pending>,
    hints: Vec<Hint>,
    probing: HashSet<Ipv4Addr>,
    attempts: HashMap<Ipv4Addr, Attempt>,
    busy: HashSet<Ipv4Addr>,
    reply: Instant,
}

impl Discovery {
    /// Only construct after revalidating consent. Dropping cancels all handshakes.
    pub async fn open(
        lan: Interface,
        id: Uuid,
        approved: impl Fn() -> bool + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let current = lan.clone();
        let validate: Arc<Validate> = Arc::new(move || {
            if !approved() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "LAN approval changed",
                ));
            }
            current.check()
        });
        validate()?;
        if lan.index == 0 {
            return Err(io::Error::other("Missing interface index"));
        }
        let listener = TcpListener::bind((lan.ip, PORT)).await?;
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        constrain(&socket, lan.index)?;
        socket.bind(&std::net::SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
        let multicast = socket.join_multicast_v4(&GROUP, &lan.ip).is_ok();
        socket.set_nonblocking(true)?;
        let rx = UdpSocket::from_std(socket.into())?;
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        socket.bind(&std::net::SocketAddrV4::new(lan.ip, 0).into())?;
        #[cfg(target_os = "macos")]
        constrain(&socket, lan.index)?;
        socket.set_broadcast(true)?;
        socket.set_multicast_if_v4(&lan.ip)?;
        socket.set_multicast_ttl_v4(1)?;
        socket.set_nonblocking(true)?;
        let tx = UdpSocket::from_std(socket.into())?;
        let now = Instant::now();
        Ok(Self {
            lan,
            validate,
            id,
            listener,
            rx,
            tx,
            next: now,
            first: true,
            multicast,
            fallback: now,
            pending: JoinSet::new(),
            hints: Vec::new(),
            probing: HashSet::new(),
            attempts: HashMap::new(),
            busy: HashSet::new(),
            reply: now,
        })
    }

    fn permit(&mut self, ip: Ipv4Addr) -> bool {
        if self.pending.len() >= 16 || self.busy.contains(&ip) || !self.lan.includes_peer(ip) {
            return false;
        }
        let now = Instant::now();
        if self.attempts.len() >= 1024 && !self.attempts.contains_key(&ip) {
            return false;
        }
        let entry = self.attempts.entry(ip).or_insert(Attempt {
            next: now,
            delay: 1,
        });
        entry.start(now) && self.busy.insert(ip)
    }

    pub fn connected(&mut self, ip: Ipv4Addr) {
        self.attempts.remove(&ip);
        self.remember(ip);
    }

    pub fn remember(&mut self, ip: Ipv4Addr) {
        if !self.lan.includes_peer(ip) {
            return;
        }
        self.hints.retain(|hint| hint.ip != ip);
        self.hints.insert(0, Hint::new(ip, Instant::now()));
        self.hints.truncate(MAX_KNOWN_PEERS);
    }

    pub fn disconnected(&mut self, ip: Ipv4Addr) {
        if let Some(hint) = self.hints.iter_mut().find(|h| h.ip == ip) {
            *hint = Hint::new(ip, Instant::now());
        }
    }

    fn retry_missing(&mut self, active: &Active, now: Instant) {
        // Check a few addresses per tick, leaving room for ordinary handshakes.
        let mut due: Vec<_> = self
            .hints
            .iter_mut()
            .filter(|h| h.due(now, active, &self.busy, &self.probing))
            .collect();
        due.sort_by_key(|h| h.next);
        let targets: Vec<_> = due
            .into_iter()
            .take(4)
            .map(|h| (h.ip, h.advance(now)))
            .collect();
        for (ip, tcp) in targets {
            // A unicast first beacon also works with older protocol 3 peers.
            let _ = self.announce(ip, true);
            if tcp && self.probing.len() < 4 && self.pending.len() < 16 {
                let local = self.lan.ip;
                let id = self.id;
                let validate = self.validate.clone();
                self.probing.insert(ip);
                self.pending.spawn(async move {
                    (
                        Origin::Hint,
                        ip,
                        direct(local, (ip, PORT), id, &*validate).await,
                    )
                });
            }
        }
    }

    fn announce(&self, dest: Ipv4Addr, first: bool) -> io::Result<()> {
        let bytes = serde_json::to_vec(&Beacon {
            talkin: wire::VERSION,
            id: self.id,
            port: PORT,
            first,
        })?;
        self.tx.try_send_to(&bytes, (dest, PORT).into()).map(|_| ())
    }

    pub async fn next(&mut self, active: &Active) -> io::Result<(Uuid, Link)> {
        let mut bytes = [0; 512];
        let id = self.id;
        loop {
            tokio::select! {
                _ = sleep_until(self.next) => {
                    self.tx.writable().await?;
                    (self.validate)()?;
                    let first = self.first;
                    self.first = false;
                    let now = Instant::now();
                    self.attempts.retain(|_,a| a.next + Duration::from_secs(30) > now);
                    let jitter = u64::from(Uuid::new_v4().as_bytes()[0]) % 201;
                    self.next = now + Duration::from_millis(1900 + jitter);
                    // An isolated newcomer can be invisible to an existing mesh.
                    // Periodically check broadcast even after a successful join.
                    let sent = self.multicast && self.announce(GROUP,first).is_ok();
                    if self.lan.prefix < 31 && (!sent || active.is_empty() || now >= self.fallback) {
                        let _ = self.announce(self.lan.bounds().1.into(),first);
                        self.fallback = now + Duration::from_secs(10);
                    }
                    self.retry_missing(active,now);
                }
                result = self.rx.recv_from(&mut bytes) => {
                    // Oversized datagrams can return WSAEMSGSIZE on Windows.
                    #[cfg(windows)]
                    if matches!(&result,Err(error) if error.raw_os_error()==Some(10040)) {continue}
                    let (n,addr) = result?;
                    let IpAddr::V4(ip) = addr.ip() else {continue};
                    if n >= bytes.len() || !self.lan.includes_peer(ip) {continue}
                    let Some(b) = Beacon::parse(&bytes[..n],id) else {continue};
                    if b.first && Instant::now() >= self.reply {
                        (self.validate)()?;
                        let _ = self.announce(ip,false);
                        self.reply = Instant::now() + Duration::from_millis(30);
                    }
                    if b.id <= id || active.contains_key(&b.id) || self.probing.contains(&ip) || !self.permit(ip) {continue}
                    let local = self.lan.ip;
                    let validate = self.validate.clone();
                    self.pending.spawn(async move {
                        let result = dial(local,(ip,PORT),id,b.id,&*validate).await;
                        (Origin::Discovery,ip,result)
                    });
                }
                result = self.listener.accept() => {
                    let (stream,addr) = result?;
                    let IpAddr::V4(ip) = addr.ip() else {continue};
                    if active.values().any(|addr| *addr == ip) || !self.permit(ip) {continue}
                    let validate = self.validate.clone();
                    let callback = (!self.probing.contains(&ip)).then_some((self.lan.ip,(ip,PORT)));
                    self.pending.spawn(async move { (Origin::Discovery,ip,accept(stream,id,callback,&*validate).await) });
                }
                Some(done) = self.pending.join_next(), if !self.pending.is_empty() => {
                    let (origin,ip,result) = done?;
                    match origin {
                        Origin::Hint => self.probing.remove(&ip),
                        Origin::Discovery => self.busy.remove(&ip),
                    };
                    if let Ok((remote,stream)) = result {
                        if active.contains_key(&remote) || active.values().any(|addr| *addr == ip) {continue}
                        (self.validate)()?;
                        return Ok((remote,attach(stream,self.lan.clone(),ip)))
                    }
                }
            }
        }
    }
}

type Endpoint = (Ipv4Addr, u16);

async fn connect(local: Ipv4Addr, endpoint: Endpoint) -> io::Result<TcpStream> {
    let sock = TcpSocket::new_v4()?;
    sock.bind((local, 0).into())?;
    timeout(CONNECT_TIMEOUT, sock.connect(endpoint.into())).await?
}

async fn direct(
    local: Ipv4Addr,
    endpoint: Endpoint,
    id: Uuid,
    validate: &Validate,
) -> io::Result<(Uuid, TcpStream)> {
    validate()?;
    let mut stream = connect(local, endpoint).await?;
    let remote = wire::reconnect(&mut stream, id, validate).await?;
    if remote < id {
        return Err(io::Error::other("Waiting for lower session to dial"));
    }
    Ok((remote, stream))
}

async fn dial(
    local: Ipv4Addr,
    endpoint: Endpoint,
    id: Uuid,
    expected: Uuid,
    validate: &Validate,
) -> io::Result<(Uuid, TcpStream)> {
    let (remote, stream) = direct(local, endpoint, id, validate).await?;
    if remote != expected {
        return Err(io::Error::other("Session changed"));
    }
    Ok((expected, stream))
}

async fn accept(
    mut stream: TcpStream,
    id: Uuid,
    callback: Option<(Ipv4Addr, Endpoint)>,
    validate: &Validate,
) -> io::Result<(Uuid, TcpStream)> {
    validate()?;
    let remote = wire::handshake(&mut stream, id).await?;
    if remote >= id {
        // A peer with only a cached IP cannot know who should initiate.
        // Keep the lower session as dialer, even without any UDP delivery.
        if let Some((local, endpoint)) = callback {
            drop(stream);
            return dial(local, endpoint, id, remote, validate).await;
        }
        return Err(io::Error::other("Wrong initiator"));
    }
    Ok((remote, stream))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow() -> io::Result<()> {
        Ok(())
    }

    #[tokio::test]
    async fn revoked_approval_blocks_open_and_pending_handshakes() -> io::Result<()> {
        use tokio::io::AsyncReadExt;
        let ip = Ipv4Addr::LOCALHOST;
        let id = Uuid::from_u128(1);
        let lan = Interface {
            ip,
            name: "test".into(),
            index: 1,
            prefix: 24,
        };
        let denied = io::ErrorKind::PermissionDenied;
        let result = Discovery::open(lan, id, || false).await;
        assert!(matches!(result, Err(e) if e.kind() == denied));
        let deny = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
        let listener = TcpListener::bind((ip, 0)).await?;
        let dest = (ip, listener.local_addr()?.port());
        assert_eq!(
            direct(ip, dest, id, &deny).await.unwrap_err().kind(),
            denied
        );
        assert_eq!(
            dial(ip, dest, id, Uuid::from_u128(2), &deny)
                .await
                .unwrap_err()
                .kind(),
            denied
        );
        let mut client = TcpStream::connect(dest).await?;
        let (server, address) = listener.accept().await?;
        assert_eq!(address, client.local_addr()?);
        assert_eq!(
            accept(server, id, None, &deny).await.unwrap_err().kind(),
            denied
        );
        assert_eq!(client.read(&mut [0; 1]).await?, 0);
        Ok(())
    }

    #[test]
    fn retry_only_missing_idle_addresses_even_in_an_active_room() {
        let now = Instant::now();
        let h = Hint::new([192, 168, 1, 2].into(), now);
        let idle = HashSet::new();
        let busy = HashSet::from([h.ip]);
        let id = Uuid::from_u128(1);
        let mut active = Active::from([(id, [192, 168, 1, 3].into())]);
        assert!(!h.due(now, &active, &idle, &idle));
        assert!(h.due(h.next, &active, &idle, &idle));
        assert!(!h.due(h.next, &active, &busy, &idle));
        assert!(!h.due(h.next, &active, &idle, &busy));
        active.insert(id, h.ip);
        assert!(!h.due(h.next, &active, &idle, &idle));
    }

    #[test]
    fn unicast_precedes_tcp_and_slow_retries_are_bounded() {
        let now = Instant::now();
        let mut h = Hint::new([192, 168, 1, 2].into(), now);
        assert_eq!(h.next, now + INITIAL_WAIT);
        for delay in [2, 4, 8, 16, 32, 60, 60] {
            let due = h.next;
            assert_eq!(h.advance(due), delay != 2);
            assert_eq!(h.next - due, Duration::from_secs(delay));
        }
    }

    #[tokio::test]
    async fn only_one_side_remembers_the_peer_and_udp_is_unavailable() -> io::Result<()> {
        let ip = Ipv4Addr::LOCALHOST;
        let lower = Uuid::from_u128(1);
        let higher = Uuid::from_u128(2);
        let low = TcpListener::bind((ip, 0)).await?;
        let high = TcpListener::bind((ip, 0)).await?;
        let server = |listener: &TcpListener| (ip, listener.local_addr().unwrap().port());
        let (client, host) = tokio::try_join!(direct(ip, server(&high), lower, &allow), async {
            accept(high.accept().await?.0, higher, None, &allow).await
        })?;
        assert_eq!((client.0, host.0), (higher, lower));
        assert_eq!(client.1.local_addr()?, host.1.peer_addr()?);
        drop((client, host));

        // Only the higher session knows the address. It requests a callback,
        // then accepts the actual signaling connection from the lower session.
        let (probe, client, host) = timeout(Duration::from_secs(3), async {
            tokio::join!(
                direct(ip, server(&low), higher, &allow),
                async {
                    accept(
                        low.accept().await?.0,
                        lower,
                        Some((ip, server(&high))),
                        &allow,
                    )
                    .await
                },
                async { accept(high.accept().await?.0, higher, None, &allow).await }
            )
        })
        .await?;
        assert!(probe.is_err());
        let (client, host) = (client?, host?);
        assert_eq!((client.0, host.0), (higher, lower));
        assert_eq!(client.1.local_addr()?, host.1.peer_addr()?);
        Ok(())
    }

    #[tokio::test]
    async fn simultaneous_reconnect_keeps_only_the_lower_dialer() -> io::Result<()> {
        let ip = Ipv4Addr::LOCALHOST;
        let low = TcpListener::bind((ip, 0)).await?;
        let high = TcpListener::bind((ip, 0)).await?;
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let (out_a, in_a, out_b, in_b) = tokio::join!(
            direct(ip, (ip, high.local_addr()?.port()), a, &allow),
            async { accept(low.accept().await?.0, a, None, &allow).await },
            direct(ip, (ip, low.local_addr()?.port()), b, &allow),
            async { accept(high.accept().await?.0, b, None, &allow).await }
        );
        assert_eq!(out_a?.0, b);
        assert_eq!(in_b?.0, a);
        assert!(in_a.is_err() && out_b.is_err());
        Ok(())
    }
    #[tokio::test]
    async fn only_lower_session_can_initiate() -> io::Result<()> {
        for (incoming, allowed) in [(1, true), (2, false), (3, false)] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
            let mut client = TcpStream::connect(listener.local_addr()?).await?;
            let (server, _) = listener.accept().await?;
            let (_, result) = tokio::join!(
                wire::handshake(&mut client, Uuid::from_u128(incoming)),
                accept(server, Uuid::from_u128(2), None, &allow)
            );
            assert_eq!(result.is_ok(), allowed);
        }
        Ok(())
    }
    #[test]
    fn v3_only_and_no_self() {
        let id = Uuid::new_v4();
        let mut b = Beacon {
            talkin: 3,
            id,
            port: PORT,
            first: true,
        };
        let other = Uuid::new_v4();
        let bytes = serde_json::to_vec(&b).unwrap();
        assert!(Beacon::parse(&bytes, id).is_none());
        assert_eq!(Beacon::parse(&bytes, other).unwrap().id, id);
        b.talkin = 2;
        assert!(Beacon::parse(&serde_json::to_vec(&b).unwrap(), other).is_none());
    }
    #[test]
    fn capped_retry() {
        let mut now = Instant::now();
        let mut a = Attempt {
            next: now,
            delay: 1,
        };
        for delay in [1, 2, 4, 8, 10, 10] {
            assert!(a.start(now));
            assert!(!a.start(now));
            now += Duration::from_secs(delay);
            assert_eq!(a.next, now);
        }
    }
}
