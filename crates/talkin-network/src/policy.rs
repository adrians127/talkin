use crate::Signal;
use std::{io, net::Ipv4Addr};

fn malformed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid WebRTC signaling payload",
    )
}

/// Accept only a host UDP endpoint on the same address as the TCP sender.
/// Do not pass related addresses, mDNS names, or unrecognized extensions through.
fn allowed(candidate: &str, sender: Ipv4Addr) -> bool {
    if candidate.len() > 1024 || !candidate.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
        return false;
    }
    let Some(body) = candidate.strip_prefix("candidate:") else {
        return false;
    };
    let mut fields = body.split(' ');
    let Some(foundation) = fields.next() else {
        return false;
    };
    if foundation.is_empty()
        || !foundation
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
        || fields.next() != Some("1")
        || !fields.next().is_some_and(|p| p.eq_ignore_ascii_case("udp"))
        || fields.next().and_then(|s| s.parse::<u32>().ok()).is_none()
        || fields.next().and_then(|s| s.parse::<Ipv4Addr>().ok()) != Some(sender)
        || !fields
            .next()
            .is_some_and(|s| s.parse::<u16>().is_ok_and(|p| p != 0))
        || fields.next() != Some("typ")
        || fields.next() != Some("host")
    {
        return false;
    }
    while let Some(key) = fields.next() {
        let Some(value) = fields.next() else {
            return false;
        };
        match key {
            "generation" | "network-id" | "network-cost" if value.parse::<u32>().is_ok() => {}
            "ufrag"
                if !value.is_empty()
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/')) => {}
            _ => return false,
        }
    }
    true
}

fn sanitize_sdp(sdp: &str, sender: Ipv4Addr) -> io::Result<String> {
    if !sdp.starts_with("v=0\r\n") && !sdp.starts_with("v=0\n") {
        return Err(malformed());
    }
    let mut sanitized = String::new();
    for line in sdp.lines() {
        if line.contains(['\r', '\0']) || line.len() < 2 || line.as_bytes()[1] != b'=' {
            return Err(malformed());
        }
        let line = match &line[..2] {
            "a=" => {
                let attr = &line[2..];
                let key = attr.split(':').next().unwrap_or_default().trim();
                if key.eq_ignore_ascii_case("remote-candidates")
                    || (key.eq_ignore_ascii_case("candidate") && !allowed(attr, sender))
                {
                    continue;
                }
                if key.eq_ignore_ascii_case("rtcp") {
                    "a=rtcp:9 IN IP4 0.0.0.0"
                } else {
                    line
                }
            }
            // Never disclose a different interface via the default media address.
            "c=" => "c=IN IP4 0.0.0.0",
            "o=" => {
                let parts: Vec<_> = line.split_ascii_whitespace().collect();
                if parts.len() != 6 {
                    return Err(malformed());
                }
                sanitized.push_str(&format!(
                    "{} {} {} IN IP4 127.0.0.1\r\n",
                    parts[0], parts[1], parts[2]
                ));
                continue;
            }
            _ => line,
        };
        sanitized.push_str(line);
        sanitized.push_str("\r\n");
    }
    Ok(sanitized)
}

/// Apply the same rules in both directions, including embedded SDP candidates.
pub(crate) fn filter(mut signal: Signal, sender: Ipv4Addr) -> io::Result<Option<Signal>> {
    match &mut signal {
        Signal::Profile { name, .. }
            if name.trim().is_empty()
                || name.chars().count() > 40
                || name.chars().any(char::is_control) =>
        {
            return Err(malformed())
        }
        Signal::VideoOffer(_, sdp)
        | Signal::VideoAnswer(_, sdp)
        | Signal::Offer(sdp)
        | Signal::Answer(sdp) => *sdp = sanitize_sdp(sdp, sender)?,
        Signal::Ice {
            candidate,
            mid,
            index,
        } => {
            if mid.len() > 64
                || !mid.bytes().all(|b| b.is_ascii_graphic())
                || *index > i32::MAX as u32
            {
                return Err(malformed());
            }
            if !allowed(candidate, sender) {
                return Ok(None);
            }
        }
        _ => {}
    }
    Ok(Some(signal))
}

#[cfg(test)]
mod tests {
    use super::*;
    const HOST: &str = "candidate:123 1 udp 2122260223 192.168.1.10 57623 typ host generation 0 ufrag 5ThA network-id 2 network-cost 10";

    #[test]
    fn exact_sender_and_udp_host_only() {
        let sender = "192.168.1.10".parse().unwrap();
        assert!(allowed(HOST, sender));
        for candidate in [
            HOST.replace("udp", "tcp"),
            HOST.replace("host", "relay"),
            HOST.replace("192.168.1.10", "192.168.1.11"),
            HOST.replace("192.168.1.10", "test.local"),
            HOST.replace("192.168.1.10", "fe80::1"),
            format!("{HOST}\r\na={HOST}"),
            format!("{HOST} raddr 10.1.0.1"),
        ] {
            assert!(!allowed(&candidate, sender));
        }
    }

    #[test]
    fn filters_sdp_and_trickle() {
        let sender = "192.168.1.10".parse().unwrap();
        let other = HOST.replace("192.168.1.10", "10.0.0.1");
        let sdp = format!("v=0\no=- 1 2 IN IP4 10.0.0.1\nc=IN IP4 10.0.0.1\na=rtcp:9 IN IP4 10.0.0.1\na={HOST}\na={other}\na=remote-candidates:1 10.0.0.1 1234\n");
        let result = sanitize_sdp(&sdp, sender).unwrap();
        assert!(!result.contains("10.0.0.1"));
        assert!(result.contains(HOST));
        assert!(filter(
            Signal::Ice {
                candidate: other,
                mid: "0".into(),
                index: 0
            },
            sender
        )
        .unwrap()
        .is_none());
        assert!(sanitize_sdp("v=0\ns=hello\ra=candidate:h\n", sender).is_err());
    }
}
