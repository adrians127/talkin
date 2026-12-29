//! Private reconnect hints. A verified transport is the only source of new addresses.
use super::*;
use std::{collections::BTreeMap, net::Ipv4Addr, time::SystemTime};
use talkin_network::MAX_KNOWN_PEERS;

const DAY: u64 = 86400;
const MAX_AGE: u64 = 30 * DAY;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct KnownPeers(BTreeMap<String, Vec<Seen>>);

#[derive(Clone, Serialize, Deserialize)]
struct Seen {
    ip: Ipv4Addr,
    last_seen: u64,
}

impl Seen {
    fn recent(&self, now: u64) -> bool {
        now.checked_sub(self.last_seen)
            .is_some_and(|age| age < MAX_AGE)
    }
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Preferences {
    fn trusted_key<'a>(&self, candidate: &'a Candidate) -> Option<&'a str> {
        candidate
            .key
            .as_deref()
            .filter(|key| self.trusted.contains(*key))
    }

    pub(super) fn hints(&self, candidate: &Candidate, now: u64) -> Vec<Ipv4Addr> {
        self.trusted_key(candidate)
            .and_then(|key| self.known.0.get(key))
            .into_iter()
            .flatten()
            .filter(|entry| entry.recent(now) && candidate.lan.includes_peer(entry.ip))
            .take(MAX_KNOWN_PEERS)
            .map(|entry| entry.ip)
            .collect()
    }

    pub(super) fn remember(&mut self, candidate: &Candidate, ip: Ipv4Addr, now: u64) -> bool {
        let Some(key) = self.trusted_key(candidate) else {
            return false;
        };
        if !candidate.lan.includes_peer(ip) {
            return false;
        }
        let entries = self.known.0.entry(key.to_owned()).or_default();
        if entries
            .iter()
            .any(|entry| entry.ip == ip && entry.recent(now) && now - entry.last_seen < DAY)
        {
            return false;
        }
        entries.retain(|entry| entry.ip != ip && entry.recent(now));
        entries.insert(0, Seen { ip, last_seen: now });
        entries.truncate(MAX_KNOWN_PEERS);
        true
    }

    pub(super) fn forget_lan(&mut self, key: &str) {
        self.trusted.remove(key);
        self.known.0.remove(key);
    }
}
