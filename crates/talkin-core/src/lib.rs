//! Session owns consent and room lifetime. A new task and watch channel per
//! approved attachment isolate late media callbacks from subsequent rooms.
mod contracts;
mod known;
mod recovery;
mod room;
mod trial;
mod video;

use anyhow::{ensure, Context, Result};
pub use contracts::*;
pub use libwebrtc::video_frame::BoxVideoFrame;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::PathBuf, sync::Arc};
use talkin_network::Interface;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{Duration, Instant},
};
pub use trial::Trial;
use uuid::Uuid;

pub enum Control {
    Mute(bool),
    Decide(String, bool),
    Video(Uuid, VideoPreferences),
    Share(Option<u64>),
    Retry,
    Rename(String),
}
type Render = Arc<dyn Fn(BoxVideoFrame) + Send + Sync>;

struct Call {
    verified: mpsc::Receiver<std::net::Ipv4Addr>,
    state: watch::Receiver<Snapshot>,
    commands: mpsc::Sender<Control>,
    task: JoinHandle<()>,
}
impl Drop for Call {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Preferences {
    settings: Settings,
    trusted: BTreeSet<String>,
    #[serde(default)]
    known: known::KnownPeers,
}

#[derive(Clone, PartialEq, Debug)]
struct Candidate {
    lan: Interface,
    name: String,
    key: Option<String>,
    primary: bool,
    generation: u32,
}
fn detect() -> Result<Vec<Candidate>> {
    let mut candidates: Vec<_> = talkin_network::interfaces()?
        .into_iter()
        .filter_map(|lan| {
            let (name, key, primary) = talkin_platform::network(lan.index)?;
            Some(Candidate {
                lan,
                name,
                key,
                primary,
                generation: talkin_platform::generation(),
            })
        })
        .collect();
    candidates.sort_by_key(|n| !n.primary);
    Ok(candidates)
}

pub struct Session {
    path: PathBuf,
    prefs: Preferences,
    computer: String,
    candidates: Vec<Candidate>,
    offers: Vec<Network>,
    selected: Option<usize>,
    status: Status,
    muted: bool,
    call: Option<Call>,
    trial: Trial,
    retry: Instant,
    pending_save: Option<Instant>,
}

impl Session {
    pub fn load(path: PathBuf) -> Self {
        let prefs = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let computer = talkin_platform::computer()
            .chars()
            .filter(|c| !c.is_control())
            .take(40)
            .collect::<String>();
        Self {
            path,
            prefs,
            computer: if computer.trim().is_empty() {
                "talkin".into()
            } else {
                computer
            },
            candidates: vec![],
            offers: vec![],
            selected: None,
            status: Status::Starting,
            muted: false,
            call: None,
            trial: Trial::default(),
            retry: Instant::now(),
            pending_save: None,
        }
    }
    fn save(&self) -> Result<()> {
        fs::create_dir_all(self.path.parent().context("storage")?)?;
        let temp = self.path.with_extension("tmp");
        fs::write(&temp, serde_json::to_vec(&self.prefs)?)?;
        fs::rename(temp, &self.path)?;
        Ok(())
    }
    fn persist_hints(&mut self, now: Instant) {
        if let (Some(index), Some(call)) = (self.selected, &mut self.call) {
            while let Ok(ip) = call.verified.try_recv() {
                if self
                    .prefs
                    .remember(&self.candidates[index], ip, known::now())
                {
                    self.pending_save.get_or_insert(now);
                }
            }
        }
        if self.pending_save.is_some_and(|due| now >= due) {
            // A transient write failure must never tear down a live room.
            self.pending_save = self.save().err().map(|_| now + Duration::from_secs(30));
        }
    }
    fn name(&self) -> String {
        let nickname = self.prefs.settings.nickname.trim();
        if nickname.is_empty() {
            self.computer.clone()
        } else {
            nickname.into()
        }
    }
    pub fn settings(&mut self, mut settings: Settings) -> Result<()> {
        settings.nickname = settings.nickname.trim().into();
        ensure!(
            settings.nickname.chars().count() <= 40
                && !settings.nickname.chars().any(char::is_control),
            "nickname"
        );
        let old = std::mem::replace(&mut self.prefs.settings, settings);
        if let Err(e) = self.save() {
            self.prefs.settings = old;
            return Err(e);
        }
        if self.call.is_some()
            && self.name()
                != self
                    .snapshot()
                    .participants
                    .first()
                    .map(|p| p.name.clone())
                    .unwrap_or_default()
        {
            self.control(Control::Rename(self.name()))?;
        }
        Ok(())
    }
    pub fn snapshot(&self) -> Snapshot {
        let mut s = self
            .call
            .as_ref()
            .map(|c| c.state.borrow().clone())
            .unwrap_or_default();
        s.status = self.status;
        s.samples = self.trial.len();
        s.settings = self.prefs.settings.clone();
        s.muted = self.muted;
        s.network = self.selected.map(|i| self.offers[i].clone());
        s.networks = self.offers.clone();
        s
    }
    pub fn trial(&self) -> Trial {
        self.trial.clone()
    }

    pub fn control(&mut self, action: Control) -> Result<()> {
        let call = self.call.as_ref().context("unavailable")?;
        let mute = if let Control::Mute(value) = &action {
            Some(*value)
        } else {
            None
        };
        call.commands
            .try_send(action)
            .map_err(|_| anyhow::anyhow!("unavailable"))?;
        if let Some(value) = mute {
            self.muted = value;
        }
        Ok(())
    }

    pub async fn leave(&mut self) {
        if let Some(mut call) = self.call.take() {
            call.task.abort();
            let _ = (&mut call.task).await;
        }
        self.selected = None;
        self.status = Status::Suspended;
        self.candidates.clear();
        self.offers.clear();
    }

    pub fn matches(&self, token: &str) -> bool {
        self.selected.is_some_and(|i| {
            self.offers[i].token == token
                && self.candidates[i].generation == talkin_platform::generation()
        })
    }

    pub async fn forget(&mut self) -> Result<()> {
        let index = self.selected.context("network")?;
        if let Some(key) = &self.candidates[index].key {
            self.prefs.forget_lan(key);
        }
        self.leave().await;
        self.save()
    }

    pub async fn approve(&mut self, token: &str) -> Result<()> {
        ensure!(self.status == Status::AwaitingTrust, "network");
        let index = self
            .offers
            .iter()
            .position(|n| n.token == token)
            .context("network")?;
        let observed = detect()?;
        ensure!(observed == self.candidates, "network");
        if let Some(key) = &observed[index].key {
            let inserted = self.prefs.trusted.insert(key.clone());
            if let Err(error) = self.save() {
                if inserted {
                    self.prefs.trusted.remove(key);
                }
                return Err(error);
            }
        }
        self.selected = Some(index);
        self.status = Status::Starting;
        Ok(())
    }

    pub async fn refresh<F: Fn(BoxVideoFrame) + Send + Sync + 'static>(
        &mut self,
        suspended: bool,
        renderer: impl FnOnce() -> F,
    ) {
        // Drain the old room under its own network identity before detaching.
        // Pending local writes can finish even while the machine is offline.
        self.persist_hints(Instant::now());
        if suspended {
            self.leave().await;
            return;
        }
        let Ok(found) = detect() else {
            self.leave().await;
            self.status = Status::Error;
            return;
        };
        self.reconcile(found).await;
        let Some(index) = self.selected else { return };
        if self.call.as_ref().is_some_and(|c| c.task.is_finished()) {
            self.call = None;
            self.status = Status::Reconnecting;
            self.retry = Instant::now() + Duration::from_secs(2);
        }
        if self.call.is_some() || Instant::now() < self.retry {
            return;
        }
        let candidate = &self.candidates[index];
        let (notify, verified) = mpsc::channel(talkin_network::MAX_KNOWN_PEERS);
        let network = room::NetworkState {
            candidate: candidate.clone(),
            hints: self.prefs.hints(candidate, known::now()),
            verified: notify,
        };
        let (updates, state) = watch::channel(Snapshot::default());
        let (commands, rx) = mpsc::channel(16);
        let trial = self.trial();
        let name = self.name();
        let muted = self.muted;
        let render = renderer();
        let task = tokio::spawn(async move {
            let _ = room::run(network, name, muted, Arc::new(render), rx, updates, trial).await;
        });
        self.call = Some(Call {
            verified,
            state,
            commands,
            task,
        });
        self.status = Status::InRoom;
    }

    async fn reconcile(&mut self, found: Vec<Candidate>) {
        if self.candidates != found {
            self.leave().await;
            self.retry = Instant::now();
            self.candidates = found;
            self.offers = self
                .candidates
                .iter()
                .map(|n| Network {
                    token: Uuid::new_v4().to_string(),
                    name: format!("{} · {}", n.name, n.lan.ip),
                    remember: n.key.is_some(),
                })
                .collect();
            let unambiguous = self.candidates.len() == 1
                || self.candidates.iter().filter(|n| n.primary).count() == 1;
            if unambiguous
                && self
                    .candidates
                    .first()
                    .and_then(|n| n.key.as_ref())
                    .is_some_and(|k| self.prefs.trusted.contains(k))
            {
                self.selected = Some(0);
            }
        }
        if self.selected.is_none() {
            self.status = if self.candidates.is_empty() {
                Status::NoNetwork
            } else {
                Status::AwaitingTrust
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn candidate(key: Option<&str>) -> Candidate {
        Candidate {
            lan: Interface {
                name: "en0".into(),
                ip: "192.168.1.1".parse().unwrap(),
                prefix: 24,
                index: 1,
            },
            name: "Wi-Fi".into(),
            key: key.map(String::from),
            primary: false,
            generation: 0,
        }
    }

    #[test]
    fn reconnect_hints_require_trust_and_the_current_subnet() {
        let mut prefs = Preferences::default();
        let mut lan = candidate(Some("a"));
        let ip = "192.168.1.2".parse().unwrap();
        assert!(!prefs.remember(&lan, ip, 1));
        prefs.trusted.extend(["a".into(), "b".into()]);
        assert!(!prefs.remember(&candidate(None), ip, 1));
        for invalid in ["192.168.1.1", "192.168.1.255", "192.168.2.2", "127.0.0.1"] {
            assert!(!prefs.remember(&lan, invalid.parse().unwrap(), 1));
        }
        assert!(prefs.remember(&lan, ip, 1));
        assert!(!prefs.remember(&lan, ip, 2));
        assert_eq!(prefs.hints(&lan, 2), vec![ip]);
        assert!(prefs.hints(&candidate(Some("b")), 2).is_empty());
        assert!(prefs.hints(&lan, 0).is_empty());
        assert!(prefs.hints(&lan, 1 + 30 * 86400).is_empty());
        lan.lan.ip = "192.168.2.1".parse().unwrap();
        assert!(prefs.hints(&lan, 2).is_empty());
    }

    #[tokio::test]
    async fn upgrade_reopen_and_forget_only_the_selected_network() {
        let path = std::env::temp_dir().join(format!("talkin-{}.json", Uuid::new_v4()));
        let old = serde_json::json!({"trusted":["a","b"],"settings":Settings::default()});
        fs::write(&path, old.to_string()).unwrap();
        let mut session = Session::load(path.clone());
        let a = candidate(Some("a"));
        let b = candidate(Some("b"));
        assert!(session.prefs.hints(&a, 1).is_empty());
        for host in 2..=18 {
            assert!(session.prefs.remember(&a, [192, 168, 1, host].into(), 1));
        }
        let ip = "192.168.1.2".parse().unwrap();
        assert!(session.prefs.remember(&b, ip, 1));
        session.save().unwrap();
        let mut session = Session::load(path.clone());
        let hints = session.prefs.hints(&a, 2);
        assert_eq!(hints.len(), talkin_network::MAX_KNOWN_PEERS);
        assert!(!hints.contains(&ip));
        session.reconcile(vec![a.clone()]).await;
        assert!(!serde_json::to_string(&session.snapshot())
            .unwrap()
            .contains("192.168.1.18"));
        session.forget().await.unwrap();
        let mut session = Session::load(path.clone());
        assert!(!session.prefs.trusted.contains("a"));
        session.prefs.trusted.insert("a".into());
        assert!(session.prefs.hints(&a, 2).is_empty());
        assert_eq!(session.prefs.hints(&b, 2), vec![ip]);
        fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn failed_hint_save_retries_even_after_losing_the_network() {
        let path = std::env::temp_dir().join(format!("talkin-{}.json", Uuid::new_v4()));
        let mut session = Session::load(path.clone());
        let lan = candidate(Some("a"));
        let ip = "192.168.1.2".parse().unwrap();
        session.prefs.trusted.insert("a".into());
        session.reconcile(vec![lan.clone()]).await;
        let (sender, verified) = mpsc::channel(1);
        sender.try_send(ip).unwrap();
        session.call = Some(Call {
            verified,
            state: watch::channel(Snapshot::default()).1,
            commands: mpsc::channel(1).0,
            task: tokio::spawn(std::future::pending()),
        });
        let now = Instant::now();
        let temp = path.with_extension("tmp");
        fs::create_dir(&temp).unwrap();
        session.persist_hints(now);
        fs::remove_dir(temp).unwrap();
        session.reconcile(vec![]).await;
        assert!(session.selected.is_none());
        session.persist_hints(now + Duration::from_secs(29));
        assert!(!path.exists());
        session.persist_hints(now + Duration::from_secs(30));
        assert!(session.pending_save.is_none());
        assert_eq!(
            Session::load(path.clone()).prefs.hints(&lan, known::now()),
            vec![ip]
        );
        fs::remove_file(path).unwrap();
    }
    #[test]
    #[ignore = "Requires a physical LAN with an OS network identity"]
    fn native_network_identity() {
        let first = detect().unwrap();
        assert!(!first.is_empty(), "No physical network");
        assert!(
            first.iter().any(|n| n.key.is_some()),
            "No persistent identity"
        );
        assert!(first == detect().unwrap(), "Unstable network identity");
    }
    #[tokio::test]
    async fn consent_tracks_identity_and_never_just_address() {
        let path = std::env::temp_dir().join(format!("talkin-{}.json", Uuid::new_v4()));
        let mut s = Session::load(path.clone());
        s.reconcile(vec![]).await;
        assert_eq!(s.status, Status::NoNetwork);
        s.reconcile(vec![candidate(None)]).await;
        assert_eq!(s.status, Status::AwaitingTrust);
        let token = s.offers[0].token.clone();
        s.prefs.trusted.insert("a".into());
        s.save().unwrap();
        let mut s = Session::load(path.clone());
        s.reconcile(vec![candidate(Some("a"))]).await;
        assert_eq!(s.selected, Some(0));
        s.reconcile(vec![candidate(Some("b"))]).await;
        assert_eq!(s.selected, None);
        assert!(s.approve(&token).await.is_err());
        assert!(s.call.is_none());
        s.reconcile(vec![candidate(Some("a")), candidate(Some("b"))])
            .await;
        assert_eq!(s.selected, None);
        s.reconcile(vec![candidate(Some("a"))]).await;
        s.forget().await.unwrap();
        let mut s = Session::load(path.clone());
        s.reconcile(vec![candidate(Some("a"))]).await;
        assert_eq!(s.status, Status::AwaitingTrust);
        fs::remove_file(path).unwrap();
    }
}
