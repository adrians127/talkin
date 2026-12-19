use if_addrs::{get_if_addrs, IfAddr};
use serde::Serialize;
use std::{io, net::Ipv4Addr, time::Duration};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Interface {
    pub name: String,
    pub index: u32,
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

fn private_range(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

fn mask(prefix: u8) -> u32 {
    u32::MAX
        .checked_shl(32 - u32::from(prefix))
        .unwrap_or_default()
}

impl Interface {
    pub(crate) fn bounds(&self) -> (u32, u32) {
        let mask = mask(self.prefix);
        (u32::from(self.ip) & mask, u32::from(self.ip) | !mask)
    }

    fn usable(&self, ip: Ipv4Addr) -> bool {
        let (first, last) = self.bounds();
        let host = u32::from(ip);
        (first..=last).contains(&host) && (self.prefix == 31 || (host != first && host != last))
    }

    pub(crate) fn includes_peer(&self, remote: Ipv4Addr) -> bool {
        remote != self.ip && private_range(remote) && self.usable(remote)
    }

    fn eligible(&self) -> bool {
        let (first, last) = self.bounds();
        private_range(first.into()) && private_range(last.into()) && self.usable(self.ip)
    }

    pub(crate) fn check(&self) -> io::Result<()> {
        if lookup(self.ip)? != *self {
            return Err(unavailable());
        }
        Ok(())
    }

    pub(crate) async fn changed(&self) -> io::Error {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if let Err(error) = self.check() {
                return error;
            }
        }
    }
}

/// Only show active, unambiguous IPv4 interfaces with a private or link-local subnet.
pub fn interfaces() -> io::Result<Vec<Interface>> {
    let mut list = Vec::new();
    for nic in get_if_addrs()? {
        if !nic.is_oper_up() {
            continue;
        }
        let IfAddr::V4(addr) = nic.addr else { continue };
        let lan = Interface {
            name: nic.name,
            index: nic.index.unwrap_or(0),
            ip: addr.ip,
            prefix: addr.prefixlen,
        };
        if u32::from(addr.netmask) == mask(lan.prefix) && lan.eligible() {
            list.push(lan);
        }
    }
    list.sort_by_key(|lan| lan.ip);
    Ok(list
        .chunk_by(|a, b| a.ip == b.ip)
        .filter_map(|group| match group {
            [one] => Some(one.clone()),
            _ => None,
        })
        .collect())
}

pub(crate) fn lookup(local: Ipv4Addr) -> io::Result<Interface> {
    interfaces()?
        .into_iter()
        .find(|lan| lan.ip == local)
        .ok_or_else(unavailable)
}

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        "Approved LAN changed or is unavailable",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lan(address: &str, prefix: u8) -> Interface {
        Interface {
            name: "en0".into(),
            index: 1,
            ip: address.parse().unwrap(),
            prefix,
        }
    }

    #[test]
    fn only_distinct_in_subnet_hosts() {
        let subnet = lan("192.168.1.130", 25);
        assert!(subnet.eligible());
        assert!(subnet.includes_peer("192.168.1.129".parse().unwrap()));
        for ip in [
            "192.168.1.130",
            "192.168.1.128",
            "192.168.1.255",
            "192.168.1.127",
            "192.168.2.1",
            "127.0.0.1",
            "8.8.8.8",
        ] {
            assert!(!subnet.includes_peer(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn avoid_wide_or_unusable_networks() {
        assert!(lan("169.254.1.2", 16).eligible());
        assert!(lan("10.0.0.2", 31).includes_peer("10.0.0.3".parse().unwrap()));
        for (ip, prefix) in [
            ("172.16.0.1", 11),
            ("192.168.1.2", 0),
            ("192.168.1.2", 32),
            ("127.0.0.1", 8),
            ("10.1.0.0", 16),
        ] {
            assert!(!lan(ip, prefix).eligible());
        }
    }
}
