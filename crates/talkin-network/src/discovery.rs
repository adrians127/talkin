use crate::{attach, wire, Interface, Link, CONNECT_TIMEOUT, PORT};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Socket, Type};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};
use tokio::{
    net::{TcpListener, TcpSocket, TcpStream, UdpSocket},
    task::JoinSet,
    time::{sleep_until, timeout, Instant},
};
use uuid::Uuid;

const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 47, 21);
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
    use windows_sys::Win32::Networking::WinSock::*;
    for (option, value) in [(IP_IFLIST, 1u32), (IP_ADD_IFLIST, index.to_be())] {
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

type Pending = (Ipv4Addr, io::Result<(Uuid, TcpStream)>);
pub struct Discovery {
    lan: Interface,
    id: Uuid,
    listener: TcpListener,
    rx: UdpSocket,
    tx: UdpSocket,
    next: Instant,
    first: bool,
    multicast: bool,
    pending: JoinSet<Pending>,
    attempts: HashMap<Ipv4Addr, Attempt>,
    busy: HashSet<Ipv4Addr>,
    reply: Instant,
}

impl Discovery {
    /// Only construct after revalidating consent. Dropping cancels all handshakes.
    pub async fn open(lan: Interface, id: Uuid) -> io::Result<Self> {
        lan.check()?;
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
            id,
            listener,
            rx,
            tx,
            next: now,
            first: true,
            multicast,
            pending: JoinSet::new(),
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

    pub async fn next(&mut self, active: &HashSet<Uuid>) -> io::Result<(Uuid, Link)> {
        let mut bytes = [0; 512];
        let id = self.id;
        loop {
            tokio::select! {
            _=sleep_until(self.next)=>{
            self.tx.writable().await?;
            let first=self.first;
            self.first=false;
            let now=Instant::now();
            self.attempts.retain(|_,a|a.next+Duration::from_secs(30)>now);
            self.next=now+Duration::from_millis(1900+u64::from(Uuid::new_v4().as_bytes()[0])%201);
            // Also broadcast periodically even with existing peers: an isolated newcomer
            // can otherwise be invisible to a mesh with working multicast.
            let sent=self.multicast && self.announce(GROUP,first).is_ok();
            if self.lan.prefix<31 && (!sent || !first || active.is_empty()){
            let _=self.announce(self.lan.bounds().1.into(),first);
            }
            }
            result=self.rx.recv_from(&mut bytes)=>{
            let Ok((n,addr))=result else {continue};
            let IpAddr::V4(ip)=addr.ip() else {continue};
            if n>=bytes.len() || !self.lan.includes_peer(ip){continue}
            let Some(b)=Beacon::parse(&bytes[..n],id) else {continue};
            if b.first && Instant::now()>=self.reply{
            let _=self.announce(ip,false);
            self.reply=Instant::now()+Duration::from_millis(30);
            }
            if b.id<=id || active.contains(&b.id) || !self.permit(ip){continue}
            let local=self.lan.ip;
            self.pending.spawn(async move{(ip,async{
            let sock=TcpSocket::new_v4()?;
            sock.bind((local,0).into())?;
            let mut stream=timeout(CONNECT_TIMEOUT,sock.connect((ip,PORT).into())).await??;
            if wire::handshake(&mut stream,id).await?!=b.id{return Err(io::Error::other("Session changed"))}
            Ok((b.id,stream))
            }.await)});
            }
            result=self.listener.accept()=>{
            let (mut stream,addr)=result?;
            let IpAddr::V4(ip)=addr.ip() else {continue};
            if !self.permit(ip){continue}
            self.pending.spawn(async move{(ip,async{
            let remote=wire::handshake(&mut stream,id).await?;
            if remote>=id{return Err(io::Error::other("Wrong initiator"))}
            Ok((remote,stream))
            }.await)});
            }
            Some(done)=self.pending.join_next(),if !self.pending.is_empty()=>{
            let (ip,result)=done?;
            self.busy.remove(&ip);
            if let Ok((remote,stream))=result{
            if active.contains(&remote){continue}
            self.lan.check()?;
            return Ok((remote,attach(stream,self.lan.clone(),ip)))
            }
            }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v2_only_and_no_self() {
        let id = Uuid::new_v4();
        let mut b = Beacon {
            talkin: 2,
            id,
            port: PORT,
            first: true,
        };
        let other = Uuid::new_v4();
        let bytes = serde_json::to_vec(&b).unwrap();
        assert!(Beacon::parse(&bytes, id).is_none());
        assert_eq!(Beacon::parse(&bytes, other).unwrap().id, id);
        b.talkin = 1;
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
