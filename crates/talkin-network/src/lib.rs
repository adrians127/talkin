//! Discovery and per-peer signaling on one approved IPv4 network.

mod video;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
pub use video::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwitchId {
    pub stream: Uuid,
    pub revision: u32,
    pub attempt: Uuid,
    pub codec: VideoCodec,
}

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
    Profile {
        name: String,
        muted: bool,
    },
    Sharing(Option<Uuid>),
    Capabilities(Vec<VideoCodec>),
    Preferences {
        stream: Uuid,
        revision: u32,
        preferences: VideoPreferences,
    },
    Applying {
        stream: Uuid,
        revision: u32,
    },
    Applied {
        stream: Uuid,
        revision: u32,
        profile: Option<VideoProfile>,
    },
    Switch(SwitchId),
    VideoOffer(SwitchId, String),
    VideoAnswer(SwitchId, String),
    Switched(SwitchId, bool),
    Bye,
}

mod discovery;
pub use discovery::{Discovery, MAX_KNOWN_PEERS};
mod lan;
mod policy;
mod wire;

pub use lan::{interfaces, Interface};

#[cfg(feature = "test-loopback")]
use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::mpsc;

#[cfg(any(test, feature = "test-loopback"))]
use tokio::net::TcpListener;
#[cfg(test)]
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
    tokio::try_join!(
        wire::handshake(&mut server, uuid::Uuid::new_v4()),
        wire::handshake(&mut client, uuid::Uuid::new_v4())
    )?;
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
            index: 1,
            ip,
            prefix: 8,
        };
        let listener = TcpListener::bind((ip, 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut host, _) = listener.accept().await.unwrap();
        tokio::try_join!(
            wire::handshake(&mut host, uuid::Uuid::new_v4()),
            wire::handshake(&mut client, uuid::Uuid::new_v4())
        )
        .unwrap();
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
