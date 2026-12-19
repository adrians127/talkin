use super::*;
use anyhow::bail;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};
use talkin_network::{Discovery, Link, Signal};
use talkin_platform::{microphone, Capture};
use talkin_rtc::{Media, Peer};
use tokio::{
    task::JoinSet,
    time::{interval, timeout, MissedTickBehavior},
};

#[derive(Default)]
struct Remote {
    person: Participant,
    report: Value,
    local_voice: bool,
}

struct Connection {
    remote: watch::Receiver<Remote>,
    tx: mpsc::Sender<Signal>,
    visible: Arc<AtomicBool>,
    peer: Arc<Peer>,
    ip: std::net::Ipv4Addr,
}
impl Connection {
    fn open(
        media: &Media,
        link: &Link,
        other: Uuid,
        draw: Render,
        state: &Snapshot,
        quality: u8,
    ) -> Result<(Self, watch::Sender<Remote>)> {
        let visible = Arc::new(AtomicBool::new(false));
        let gate = visible.clone();
        let peer = Arc::new(media.peer(link.tx.clone(), move |frame| {
            if gate.load(Ordering::Acquire) {
                draw(frame)
            }
        })?);
        peer.transmit(false)?;
        let (send, remote) = watch::channel(Remote {
            person: Participant {
                id: other.to_string(),
                name: "…".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        link.tx.try_send(profile(state))?;
        if state.sharing {
            peer.sharing(true);
            peer.quality(quality)?;
            link.tx.try_send(Signal::Sharing(true))?;
        }
        Ok((
            Self {
                remote,
                visible,
                peer,
                tx: link.tx.clone(),
                ip: link.remote,
            },
            send,
        ))
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.visible.store(false, Ordering::Release);
        self.peer.sharing(false);
    }
}

// A slow SDP operation or stats request can only stall its own peer.
async fn drive(
    local: std::net::Ipv4Addr,
    mut link: Link,
    peer: Arc<Peer>,
    offer: bool,
    remote: watch::Sender<Remote>,
) -> Result<()> {
    let limit = Duration::from_secs(12);
    let began = Instant::now();
    if offer {
        timeout(limit, peer.offer()).await??;
    }
    let mut negotiated = false;
    let mut tick = interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut voice = None;
    let mut own = None;
    loop {
        tokio::select! {
            frame = link.rx.recv() => match frame.context("closed")? {
                Signal::Bye => return Ok(()),
                Signal::Profile {name,muted} => remote.send_modify(|r| {
                    r.person.name = name;
                    r.person.muted = muted;
                }),
                Signal::Sharing(active) => remote.send_modify(|r| r.person.sharing = active),
                message => {
                    match &message {
                        Signal::Offer(_) if !offer && !negotiated => negotiated = true,
                        Signal::Answer(_) if offer && !negotiated => negotiated = true,
                        Signal::Ice{..} if negotiated => {},
                        _ => bail!("sequence"),
                    }
                    timeout(limit,peer.signal(message)).await??;
                }
            },
            _ = tick.tick() => {
                match peer.state() {
                    "connecting" if began.elapsed() < limit => continue,
                    "connected" => {},
                    _ => bail!("disconnected"),
                }
                let report = timeout(Duration::from_secs(2),peer.verified_stats(local,link.remote)).await??;
                if !remote.borrow().person.connected {
                    peer.transmit(true)?;
                }
                remote.send_modify(|r| {
                    r.person.connected = true;
                    r.person.speaking = !r.person.muted && speaking(&mut voice,&report["audioIn"]["level"]);
                    r.local_voice = speaking(&mut own,&report["inputLevel"]);
                    r.report = report;
                });
            }
        }
    }
}

fn speaking(last: &mut Option<Instant>, level: &Value) -> bool {
    if level.as_f64().unwrap_or_default() > 0.025 {
        *last = Some(Instant::now());
    }
    last.is_some_and(|t| t.elapsed() < Duration::from_millis(600))
}

#[derive(Default)]
struct Quality {
    level: u8,
    streak: i8,
}
impl Quality {
    fn sample(&mut self, overloaded: bool) -> bool {
        self.streak = if overloaded {
            self.streak.max(0) + 1
        } else {
            self.streak.min(0) - 1
        };
        let previous = self.level;
        if self.streak >= 3 {
            self.level = (self.level + 1).min(3);
            self.streak = 0
        }
        if self.streak <= -12 {
            self.level = self.level.saturating_sub(1);
            self.streak = 0
        }
        previous != self.level
    }
}
fn overloaded(report: &Value) -> bool {
    let high = |v: &Value, max: f64| v.as_f64().is_some_and(|v| v > max);
    high(&report["audioIn"]["jitterMs"], 20.)
        || high(&report["rttMs"], 80.)
        || high(&report["videoOut"]["encodeMs"], 16.)
}

fn summary(stats: &Value) -> String {
    let metric = |v: &Value| {
        v.as_f64()
            .map(|n| format!("{n:.1}"))
            .unwrap_or_else(|| "–".into())
    };
    let video = if stats
        .get("videoOut")
        .is_some_and(|v| v["width"].as_u64().unwrap_or(0) > 0)
    {
        &stats["videoOut"]
    } else {
        &stats["videoIn"]
    };
    let mut line = format!(
        "RTT {} ms · J {} ms",
        metric(&stats["rttMs"]),
        metric(&stats["audioIn"]["jitterMs"])
    );
    if video["width"].as_u64().unwrap_or_default() > 0 {
        line += &format!(
            " · {}×{} {} fps {}",
            video["width"],
            video["height"],
            metric(&video["fps"]),
            video["codec"].as_str().unwrap_or_default()
        );
    }
    line
}

fn profile(state: &Snapshot) -> Signal {
    Signal::Profile {
        name: state.participants[0].name.clone(),
        muted: state.muted || state.microphone != Microphone::Live,
    }
}

fn broadcast(peers: &BTreeMap<Uuid, Connection>, message: Signal) {
    for connection in peers.values() {
        if connection.tx.try_send(message.clone()).is_err() {
            connection.peer.close();
        }
    }
}

// A remote already presenting blocks a local request. During simultaneous
// starts the lower UUID wins even if its capture is still preparing.
fn winner(local: Uuid, sharing: bool, remote: Option<Uuid>) -> Option<Uuid> {
    remote.into_iter().chain(sharing.then_some(local)).min()
}

fn ensure_media(media: &mut Option<Media>) -> Result<&Media> {
    if media.is_none() {
        *media = Some(Media::open()?);
    }
    Ok(media.as_ref().unwrap())
}

pub(super) async fn run(
    lan: Interface,
    name: String,
    muted: bool,
    render: Render,
    mut commands: mpsc::Receiver<Control>,
    updates: watch::Sender<Snapshot>,
    trial: Trial,
) -> Result<()> {
    let id = Uuid::new_v4();
    let local = lan.ip;
    let mut discovery = Discovery::open(lan, id).await?;
    let mut state = Snapshot {
        muted,
        participants: vec![Participant {
            id: id.to_string(),
            name,
            muted,
            connected: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut media = None;
    let mut peers: BTreeMap<Uuid, Connection> = BTreeMap::new();
    let mut active = HashSet::new();
    let mut workers = JoinSet::new();
    let mut permission: JoinSet<bool> = JoinSet::new();
    let mut capture: Option<Capture> = None;
    let mut starting = None;
    let began = Instant::now();
    let mut tick = interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut stats = Instant::now();
    let mut quality = Quality::default();
    let mut listeners = 0;
    loop {
        let old = profile(&state);
        let was_sharing = state.sharing;
        tokio::select! {
            incoming = discovery.next(&active) => {
                let (other,link) = incoming?;
                let Ok(engine) = ensure_media(&mut media) else {
                    state.error = Some("audio".into());
                    updates.send_replace(state.clone());
                    continue;
                };
                let Ok((connection,send)) = Connection::open(
                    engine, &link, other, render.clone(), &state, quality.level
                ) else { continue };
                let peer = connection.peer.clone();
                peers.insert(other,connection);
                active.insert(other);
                workers.spawn(async move {
                    let _ = drive(local,link,peer,id<other,send).await;
                    other
                });
                state.error = None;
            }
            Some(done) = workers.join_next(), if !workers.is_empty() => {
                let other = done?;
                active.remove(&other);
                peers.remove(&other);
            }
            command = commands.recv() => match command.context("closed")? {
                Control::Mute(value) => state.muted = value,
                Control::Rename(name) => state.participants[0].name = name,
                Control::Retry => if state.microphone == Microphone::Unavailable {
                    state.microphone = Microphone::Idle;
                },
                Control::Share(None) => {
                    capture = None;
                    starting = None;
                },
                Control::Share(Some(display)) => {
                    if state.presenter.is_none() && starting.is_none() {
                        let Ok(engine) = ensure_media(&mut media) else {
                            state.error = Some("audio".into());
                            updates.send_replace(state.clone());
                            continue;
                        };
                        state.error = None;
                        let source = engine.source();
                        starting = Some(Box::pin(Capture::start(display,source)));
                    }
                }
            },
            Some(allowed) = permission.join_next(), if !permission.is_empty() => {
                if listeners > 0 && !state.muted {
                    state.microphone = if allowed.unwrap_or(false) && media.as_ref().unwrap().record(true) {
                        Microphone::Live
                    } else {
                        Microphone::Unavailable
                    };
                }
            },
            result = async { starting.as_mut().unwrap().await }, if starting.is_some() => {
                starting = None;
                match result {
                    Ok(stream) => capture = Some(stream),
                    Err(_) => state.error = Some("capture".into()),
                }
            },
            _ = tick.tick() => {}
        }

        let remote = peers.iter().find_map(|(id, c)| {
            let r = c.remote.borrow();
            (r.person.connected && r.person.sharing).then_some(*id)
        });
        let previous_listeners = listeners;
        listeners = peers
            .values()
            .filter(|c| c.remote.borrow().person.connected)
            .count();
        if listeners == 0 || state.muted {
            if state.microphone == Microphone::Live {
                if let Some(m) = &media {
                    m.record(false);
                }
            }
            state.microphone = Microphone::Idle;
        } else if state.microphone == Microphone::Idle && permission.is_empty() {
            state.microphone = Microphone::Requesting;
            permission.spawn_blocking(microphone);
        }
        if capture.as_ref().is_some_and(|c| !c.running()) {
            capture = None;
            state.error = Some("capture".into());
        }
        if (previous_listeners > 0 && listeners == 0)
            || winner(id, capture.is_some() || starting.is_some(), remote)
                .is_some_and(|winner| winner != id)
        {
            capture = None;
            starting = None;
        }
        if peers.is_empty() && capture.is_none() && starting.is_none() {
            media = None;
        }
        state.sharing = capture.is_some();
        state.preparing = starting.is_some();
        let presenter = winner(id, state.sharing, remote);
        state.presenter = presenter.map(|p| p.to_string());
        state.receiving = presenter.is_some_and(|p| p != id);
        if profile(&state) != old {
            broadcast(&peers, profile(&state));
        }
        if was_sharing != state.sharing {
            quality = Quality::default();
            for c in peers.values() {
                c.peer.sharing(state.sharing);
                if state.sharing {
                    let _ = c.peer.quality(0);
                }
            }
            broadcast(&peers, Signal::Sharing(state.sharing));
        }

        state.participants.truncate(1);
        let me = &mut state.participants[0];
        me.muted = state.muted || state.microphone == Microphone::Unavailable;
        me.sharing = state.sharing;
        me.speaking = state.microphone == Microphone::Live
            && peers.values().any(|c| c.remote.borrow().local_voice);
        let sample = stats.elapsed() >= Duration::from_secs(1);
        if sample {
            stats = Instant::now();
            state.stats.clear();
        }
        let mut congested = false;
        for (&other, c) in &peers {
            c.visible.store(presenter == Some(other), Ordering::Release);
            let remote = c.remote.borrow();
            let mut person = remote.person.clone();
            person.sharing = presenter == Some(other);
            if person.connected {
                discovery.connected(c.ip);
            }
            state.participants.push(person);
            if sample && !remote.report.is_null() {
                state.stats.push(format!(
                    "{} · {}",
                    remote.person.name,
                    summary(&remote.report)
                ));
                trial.record(began.elapsed(), 10, &state, remote.report.clone());
                congested |= overloaded(&remote.report);
            }
        }
        if sample && state.sharing && quality.sample(congested) {
            for c in peers.values() {
                if c.peer.quality(quality.level).is_err() {
                    state.error = Some("quality".into());
                }
            }
        }
        updates.send_replace(state.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deterministic_presenter() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert_eq!(winner(a, true, Some(b)), Some(a));
        assert_eq!(winner(b, true, Some(a)), Some(a));
        assert_eq!(winner(a, false, Some(b)), Some(b));
    }
    #[test]
    fn reduce_fps_before_resolution_and_recover_slowly() {
        let mut q = Quality::default();
        for level in 1..=3 {
            for _ in 0..3 {
                q.sample(true);
            }
            assert_eq!(q.level, level);
        }
        for _ in 0..12 {
            q.sample(false);
        }
        assert_eq!(q.level, 2);
    }
    #[test]
    fn missing_metrics_are_unknown() {
        assert!(summary(&Value::Null).contains("RTT –"));
    }
}
