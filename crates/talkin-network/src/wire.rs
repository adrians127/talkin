use crate::{discovery::Validate, policy, Signal, CONNECT_TIMEOUT};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::timeout;

const MAX_BYTES: usize = 128 * 1024;
const HEARTBEAT: Duration = Duration::from_secs(5);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    talkin: u16,
    id: uuid::Uuid,
}

pub(crate) const VERSION: u16 = 3;

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

async fn read<T: DeserializeOwned>(reader: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    let len = reader.read_u32().await? as usize;
    if !(1..=MAX_BYTES).contains(&len) {
        return Err(invalid("Invalid frame length"));
    }
    let mut payload = vec![0; len];
    reader.read_exact(&mut payload).await?;
    serde_json::from_slice(&payload).map_err(|_| invalid("Invalid JSON frame"))
}

async fn write<T: Serialize>(
    writer: &mut (impl AsyncWrite + Unpin),
    message: &T,
) -> io::Result<()> {
    let payload = serde_json::to_vec(message)?;
    if payload.len() > MAX_BYTES {
        return Err(invalid("Frame too large"));
    }
    writer.write_u32(payload.len() as u32).await?;
    writer.write_all(&payload).await
}

pub(crate) async fn handshake(stream: &mut TcpStream, id: uuid::Uuid) -> io::Result<uuid::Uuid> {
    exchange(stream, id, None).await
}

/// A remembered address may now belong to a different service. Wait for a
/// valid Talkin greeting before writing anything to a speculative connection.
pub(crate) async fn reconnect(
    stream: &mut TcpStream,
    id: uuid::Uuid,
    validate: &Validate,
) -> io::Result<uuid::Uuid> {
    exchange(stream, id, Some(validate)).await
}

async fn exchange(
    stream: &mut TcpStream,
    id: uuid::Uuid,
    read_first: Option<&Validate>,
) -> io::Result<uuid::Uuid> {
    stream.set_nodelay(true)?;
    timeout(CONNECT_TIMEOUT, async {
        let hello = Hello {
            talkin: VERSION,
            id,
        };
        if read_first.is_none() {
            write(stream, &hello).await?;
        }
        let peer = read::<Hello>(stream).await?;
        if peer.talkin != VERSION || peer.id == id || peer.id.is_nil() {
            return Err(invalid("Incompatible talkin version"));
        }
        if let Some(validate) = read_first {
            validate()?;
            write(stream, &hello).await?;
        }
        Ok(peer.id)
    })
    .await?
}

pub(crate) async fn receive(
    mut reader: impl AsyncRead + Unpin,
    inbound: &mpsc::Sender<Signal>,
    remote: Ipv4Addr,
) -> io::Result<()> {
    loop {
        // JSON null is a heartbeat, not delivered to the media engine.
        let Some(frame) = timeout(HEARTBEAT * 3, read::<Option<Signal>>(&mut reader)).await??
        else {
            continue;
        };
        let Some(frame) = policy::filter(frame, remote)? else {
            continue;
        };
        let bye = frame == Signal::Bye;
        if timeout(CONNECT_TIMEOUT, inbound.send(frame))
            .await?
            .is_err()
            || bye
        {
            return Ok(());
        }
    }
}

pub(crate) async fn send(
    mut writer: impl AsyncWrite + Unpin,
    mut outbound: mpsc::Receiver<Signal>,
    local: Ipv4Addr,
) -> io::Result<()> {
    loop {
        let frame = match timeout(HEARTBEAT, outbound.recv()).await {
            Err(_) => None,
            Ok(None) => return Ok(()),
            Ok(Some(signal)) => {
                let Some(signal) = policy::filter(signal, local)? else {
                    continue;
                };
                Some(signal)
            }
        };
        timeout(CONNECT_TIMEOUT, write(&mut writer, &frame)).await??;
        if frame == Some(Signal::Bye) {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn stale_hint_gets_no_tcp_payload_before_a_compatible_hello() -> io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let mut client = TcpStream::connect(listener.local_addr()?).await?;
        let (mut host, _) = listener.accept().await?;
        write(
            &mut host,
            &Hello {
                talkin: 2,
                id: uuid::Uuid::new_v4(),
            },
        )
        .await?;
        assert!(reconnect(&mut client, uuid::Uuid::new_v4(), &|| Ok(()))
            .await
            .is_err());
        drop(client);
        assert_eq!(host.read(&mut [0; 1]).await?, 0);
        Ok(())
    }

    #[tokio::test]
    async fn malformed_and_oversized_frames_fail_before_delivery() {
        for bytes in [
            u32::MAX.to_be_bytes().to_vec(),
            vec![0, 0, 0, 0],
            vec![0, 0, 0, 1, b'?'],
            vec![0, 0, 0, 5, b'{'],
        ] {
            assert!(read::<Signal>(&mut &bytes[..]).await.is_err());
        }
        assert!(
            write(&mut Vec::new(), &Signal::Offer("v".repeat(MAX_BYTES)))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn tcp_handshake_rejects_version_mismatch() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (mut host, _) = listener.accept().await.unwrap();
        write(
            &mut client,
            &Hello {
                talkin: 1,
                id: uuid::Uuid::new_v4(),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            handshake(&mut host, uuid::Uuid::new_v4())
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[tokio::test]
    async fn partial_reads_and_bye_preserve_order() {
        let (client, server) = duplex(3);
        let (out, tx) = mpsc::channel(8);
        let (rx, mut incoming) = mpsc::channel(8);
        let ip = "10.0.0.1".parse().unwrap();
        let signals = [
            Signal::Offer("v=0\r\n".into()),
            Signal::Sharing(Some(uuid::Uuid::new_v4())),
            Signal::Bye,
        ];
        for signal in &signals {
            out.send(signal.clone()).await.unwrap();
        }
        let (sent, received) = tokio::join!(send(client, tx, ip), receive(server, &rx, ip));
        sent.unwrap();
        received.unwrap();
        for signal in signals {
            assert_eq!(incoming.try_recv(), Ok(signal));
        }
    }
}
