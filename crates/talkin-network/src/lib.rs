//! Two-peer, manually approved LAN signaling for the media prototype.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Signal {
    Offer(String),
    Answer(String),
    Ice {
        candidate: String,
        mid: String,
        index: u32,
    },
    Sharing(bool),
    Bye,
}

mod lan;
mod policy;
mod wire;

pub use lan::{interfaces, Interface};

use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;

pub const PORT: u16 = 47321;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// A single peer. Dropping rx or all tx handles closes the socket.
/// A closed inbound channel means the session must release its media immediately.
#[derive(Debug)]
pub struct Link {
    pub remote: Ipv4Addr,
    pub tx: mpsc::Sender<Signal>,
    pub rx: mpsc::Receiver<Signal>,
}

/// Call only with an explicitly approved local address. The host offers SDP.
pub async fn host(lan: Interface) -> io::Result<Link> {
    lan.check()?;
    let local = lan.ip;
    let listener = TcpListener::bind((local, PORT)).await?;
    tokio::select! {
        err = lan.changed() => Err(err),
        result = async {
            loop {
                let (mut stream, addr) = listener.accept().await?;
                let IpAddr::V4(remote) = addr.ip() else {continue};
                if lan.includes_peer(remote) && wire::handshake(&mut stream).await.is_ok() {
                    lan.check()?;
                    return Ok(attach(stream, lan.clone(), remote));
                }
            }
        } => result,
    }
}

/// Call only with an explicitly approved local address. No DNS or fallback routes.
pub async fn join(lan: Interface, remote: Ipv4Addr) -> io::Result<Link> {
    lan.check()?;
    let local = lan.ip;
    if !lan.includes_peer(remote) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Peer is outside the approved LAN or is not a distinct host",
        ));
    }
    let socket = TcpSocket::new_v4()?;
    socket.bind((local, 0).into())?;
    tokio::select! {
        err = lan.changed() => Err(err),
        result = async {
            let mut stream = timeout(CONNECT_TIMEOUT, socket.connect((remote, PORT).into())).await??;
            wire::handshake(&mut stream).await?;
            lan.check()?;
            Ok(attach(stream, lan.clone(), remote))
        } => result,
    }
}

fn attach(stream: TcpStream, lan: Interface, remote: Ipv4Addr) -> Link {
    let (tx, outbound) = mpsc::channel(32);
    let (inbound, rx) = mpsc::channel(32);
    tokio::spawn(async move {
        let (reader, writer) = stream.into_split();
        // Keep reads and writes in independent futures. In particular a write must
        // never cancel a partially completed length-prefixed read.
        tokio::select! {
            _ = lan.changed() => {},
            _ = inbound.closed() => {},
            _ = wire::receive(reader, &inbound, remote) => {},
            _ = wire::send(writer, outbound, lan.ip) => {},
        }
    });
    Link { remote, tx, rx }
}

/// Exercise the production framing and candidate filters without a second
/// machine. The TCP endpoints stay on loopback. WebRTC uses the selected NIC.
#[cfg(feature = "test-loopback")]
pub async fn test_pair(lan: Interface) -> io::Result<(Link, Link)> {
    lan.check()?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let mut client = TcpStream::connect(listener.local_addr()?).await?;
    let (mut server, addr) = listener.accept().await?;
    if addr != client.local_addr()? {
        return Err(io::Error::other("Unexpected loopback client"));
    }
    tokio::try_join!(wire::handshake(&mut server), wire::handshake(&mut client))?;
    let ip = lan.ip;
    Ok((attach(server, lan.clone(), ip), attach(client, lan, ip)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_handshake_bidirectional_signals_and_drop() {
        // Exercise real TCP sockets without relaxing the public LAN policy.
        let ip = Ipv4Addr::LOCALHOST;
        let lan = Interface {
            name: "test".into(),
            ip,
            prefix: 8,
        };
        let listener = TcpListener::bind((ip, 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut host, _) = listener.accept().await.unwrap();
        tokio::try_join!(wire::handshake(&mut host), wire::handshake(&mut client)).unwrap();
        let mut a = attach(host, lan.clone(), ip);
        let mut b = attach(client, lan, ip);
        a.tx.send(Signal::Offer("v=0\r\n".into())).await.unwrap();
        assert_eq!(b.rx.recv().await, Some(Signal::Offer("v=0\r\n".into())));
        b.tx.send(Signal::Answer("v=0\r\n".into())).await.unwrap();
        assert_eq!(a.rx.recv().await, Some(Signal::Answer("v=0\r\n".into())));
        drop(b.rx);
        assert!(timeout(Duration::from_millis(750), a.rx.recv())
            .await
            .unwrap()
            .is_none());
    }
}
