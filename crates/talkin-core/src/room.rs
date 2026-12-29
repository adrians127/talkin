mod playback;
use super::*;
use crate::recovery::{low, Recovery, Scope};
use anyhow::bail;
use playback::{Command, Playback};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    net::Ipv4Addr,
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
    outgoing: Option<(Uuid, OutgoingVideo)>,
    playback: Option<VideoPlaybackState>,
    local_voice: bool,
}

struct Connection {
    remote: watch::Receiver<Remote>,
    commands: mpsc::Sender<Command>,
    tx: mpsc::Sender<Signal>,
    visible: Arc<AtomicBool>,
    peer: Arc<Peer>,
    ip: std::net::Ipv4Addr,
    remembered: bool,
}
impl Connection {
    fn open(
        media: &Media,
        link: &Link,
        other: Uuid,
        draw: Render,
        state: &Snapshot,
        commands: mpsc::Sender<Command>,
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
        link.tx.try_send(Signal::Capabilities(peer.available()))?;
        Ok((
            Self {
                remote,
                commands,
                visible,
                peer,
                tx: link.tx.clone(),
                ip: link.remote,
                remembered: false,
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

// WebRTC keeps the previous encode counters across shares on the same connection.
// Establish a baseline before enabling the encoder for each new share.
#[derive(Default)]
struct SenderStats {
    stream: Option<Uuid>,
    baseline: Option<u64>,
    started: bool,
}

impl SenderStats {
    fn sample(&mut self, report: &Value) -> Option<(Uuid, OutgoingVideo)> {
        let stream = self.stream?;
        let video = &report["videoOut"];
        let count = video["encoded"].as_u64().unwrap_or_default();
        let baseline = self.baseline.get_or_insert(count);
        if count < *baseline {
            *baseline = 0;
        }
        self.started |= count > *baseline;
        let width = u32::try_from(video["width"].as_u64()?).ok()?;
        let height = u32::try_from(video["height"].as_u64()?).ok()?;
        if !self.started || count == 0 || width == 0 || height == 0 {
            return None;
        }
        Some((
            stream,
            OutgoingVideo {
                width,
                height,
                fps: video["fps"].as_f64(),
                codec: video["codec"].as_str().and_then(VideoCodec::from_mime),
                bps: video["bitrateBps"].as_f64(),
            },
        ))
    }
}

// A slow SDP operation or stats request can only stall its own peer.
async fn drive(
    local: std::net::Ipv4Addr,
    mut link: Link,
    peer: Arc<Peer>,
    offer: bool,
    remote: watch::Sender<Remote>,
    mut commands: mpsc::Receiver<Command>,
) -> Result<()> {
    let limit = Duration::from_secs(12);
    let began = Instant::now();
    if offer {
        timeout(limit, peer.offer()).await??;
    }
    let mut video = Playback::new(&peer, &link.tx, offer);
    let mut sender = SenderStats::default();
    let mut negotiated = false;
    let mut tick = interval(Duration::from_millis(250));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut voice = None;
    let mut own = None;
    loop {
        tokio::select! {
            command = commands.recv() => {
                let command = command.context("closed")?;
                if let Command::Share(stream,_) = &command {
                    sender = SenderStats { stream: *stream, ..Default::default() };
                }
                video.command(command)?;
                remote.send_modify(|r| r.playback = video.snapshot());
            },
            frame = link.rx.recv() => match frame.context("closed")? {
                Signal::Bye => return Ok(()),
                Signal::Profile {name,muted} => remote.send_modify(|r| {
                    r.person.name = name;
                    r.person.muted = muted;
                }),
                message => {
                    match &message {
                        Signal::Offer(_) if !offer && !negotiated => {
                            timeout(limit, peer.signal(message)).await??;
                            negotiated = true;
                        }
                        Signal::Answer(_) if offer && !negotiated => {
                            timeout(limit, peer.signal(message)).await??;
                            negotiated = true;
                        }
                        Signal::Ice{..} if negotiated => timeout(limit, peer.signal(message)).await??,
                        _ => timeout(limit, video.signal(message, negotiated)).await??,
                    }
                    remote.send_modify(|r| {
                        r.playback = video.snapshot();
                        r.person.sharing = r.playback.is_some();
                    });
                }
            },
            _ = tick.tick() => {
                match peer.state() {
                    "connecting" if began.elapsed() < limit => continue,
                    "connected" => {},
                    _ => bail!("disconnected"),
                }
                let mut report = timeout(Duration::from_secs(2),peer.verified_stats(local,link.remote)).await??;
                if !remote.borrow().person.connected {
                    peer.transmit(true)?;
                }
                let outgoing = sender.sample(&report);
                timeout(limit, video.tick(&mut report)).await??;
                remote.send_modify(|r| {
                    r.playback = video.snapshot();
                    r.person.connected = true;
                    r.person.speaking = !r.person.muted && speaking(&mut voice,&report["audioIn"]["level"]);
                    r.local_voice = speaking(&mut own,&report["inputLevel"]);
                    r.outgoing = outgoing;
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

pub(super) struct NetworkState {
    pub candidate: Candidate,
    pub hints: Vec<Ipv4Addr>,
    pub verified: mpsc::Sender<Ipv4Addr>,
}

pub(super) async fn run(
    network: NetworkState,
    name: String,
    muted: bool,
    render: Render,
    mut commands: mpsc::Receiver<Control>,
    updates: watch::Sender<Snapshot>,
    trial: Trial,
) -> Result<()> {
    let id = Uuid::new_v4();
    let candidate = network.candidate;
    let local = candidate.lan.ip;
    let mut discovery = Discovery::open(candidate.lan.clone(), id).await?;
    let approved = move || {
        candidate.generation == talkin_platform::generation()
            && talkin_platform::network(candidate.lan.index)
                .is_some_and(|(_, key, _)| key == candidate.key)
    };
    for ip in network.hints.into_iter().rev() {
        discovery.remember(ip);
    }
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
    let mut active = HashMap::new();
    let mut workers = JoinSet::new();
    let mut permission: JoinSet<bool> = JoinSet::new();
    let mut capture: Option<Capture> = None;
    let mut starting = None;
    let began = Instant::now();
    let mut preview = interval(Duration::from_secs_f64(1. / 30.));
    preview.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tick = interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut stats = Instant::now();
    let mut stream = None;
    let mut listeners = 0;
    let mut recovery = Recovery::default();
    let mut request_low = false;
    loop {
        let old = profile(&state);
        let was_sharing = state.sharing;
        tokio::select! {
            incoming = discovery.next(&active, &approved) => {
                let (other,link) = incoming?;
                let Ok(engine) = ensure_media(&mut media) else {
                    state.error = Some("audio".into());
                    updates.send_replace(state.clone());
                    continue;
                };
                let (video_tx, video_rx) = mpsc::channel(8);
                if stream.is_some() {
                    video_tx.try_send(Command::Share(stream,capture.as_ref().is_none_or(|c|c.av1)))?;
                    if let Some(id)=stream.filter(|_|recovery.software()){video_tx.try_send(Command::Software(id))?;}
                }
                let Ok((connection,send)) = Connection::open(
                    engine, &link, other, render.clone(), &state, video_tx
                ) else { continue };
                let peer = connection.peer.clone();
                peers.insert(other,connection);
                active.insert(other,link.remote);
                workers.spawn(async move {
                    let _ = drive(local,link,peer,id<other,send,video_rx).await;
                    other
                });
                state.error = None;
            }
            Some(done) = workers.join_next(), if !workers.is_empty() => {
                let other = done?;
                active.remove(&other);
                if let Some(peer) = peers.remove(&other) {
                    if peer.remembered { discovery.disconnected(peer.ip); }
                }
            }
            command = commands.recv() => match command.context("closed")? {
                Control::Decide(token,allow)=>{
                    match recovery.decide(&token,allow){
                        Some(Scope::Send(id)) if stream==Some(id)=>{
                            if allow{
                                for peer in peers.values(){let _=peer.commands.try_send(Command::Software(id));}
                            }else{capture=None;}
                        }
                        Some(Scope::Receive(_, _))=>request_low=allow,
                        _=>{}
                    }
                }
                Control::Video(_,_) if recovery.software()||recovery.denied()=>state.error=Some("quality".into()),
                Control::Video(stream, prefs) => {
                    if let Some(c) = peers.values().find(|c| c.visible.load(Ordering::Acquire)) {
                        if c.commands.try_send(Command::Select(stream, prefs)).is_err() {
                            state.error = Some("quality".into());
                        }
                    }
                },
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
                    Ok(stream) => capture = stream,
                    Err(_) => state.error = Some("capture".into()),
                }
            },
            _ = preview.tick(), if capture.is_some() => {
                if let Some(frame) = capture.as_ref().and_then(Capture::take_preview) {
                    state.source = Some((frame.buffer.width(), frame.buffer.height()));
                    render(frame);
                }
                continue;
            }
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
            state.source = None;
            stream = state.sharing.then(Uuid::new_v4);
            for c in peers.values() {
                if !state.sharing {
                    c.peer.sharing(false);
                }
                if c.commands
                    .try_send(Command::Share(
                        stream,
                        capture.as_ref().is_none_or(|c| c.av1),
                    ))
                    .is_err()
                {
                    c.peer.close();
                }
            }
        }
        state.playback = presenter.and_then(|id| peers.get(&id)?.remote.borrow().playback.clone());
        if cfg!(windows) {
            let mut ssrc = None;
            let mut low_ready = false;
            let scope = stream.map(Scope::Send).or_else(|| {
                let other = presenter?;
                let view = state.playback.as_ref()?;
                let peer = peers.get(&other)?;
                ssrc = peer.peer.video_ssrc();
                low_ready = !view.pending
                    && !view.failed
                    && view.applied.is_some_and(|p| {
                        p.codec == VideoCodec::H264 && p.height <= 1080 && p.fps <= 30
                    });
                Some(Scope::Receive(other, view.stream.parse().ok()?))
            });
            let failures = media.as_ref().map_or(0, Media::video_status);
            let failed = match scope {
                Some(Scope::Send(_)) => {
                    capture.as_ref().is_some_and(Capture::failed) || failures & 1 != 0
                }
                Some(Scope::Receive(_, _)) => failures & 2 != 0,
                None => false,
            };
            if let Some((send, receive, ssrc)) = recovery.update(scope, ssrc, low_ready, failed) {
                if let Some(m) = &media {
                    m.mode(send, receive, ssrc);
                }
                if send == 8 {
                    if let Some(c) = &capture {
                        c.allow_cpu();
                    }
                }
            }
            if !recovery.software() {
                request_low = false;
            }
            if let Some(Scope::Receive(other, id)) = scope {
                if request_low
                    && state.playback.as_ref().is_some_and(|p| !p.pending)
                    && peers[&other]
                        .commands
                        .try_send(Command::Select(id, low()))
                        .is_ok()
                {
                    request_low = false;
                }
            }
            if recovery.denied() {
                state.receiving = false;
                state.error = Some("quality".into());
            }
            state.recovery = recovery.pending();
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

        for (&other, c) in &mut peers {
            c.visible.store(presenter == Some(other), Ordering::Release);
            let remote = c.remote.borrow();
            let mut person = remote.person.clone();
            person.sharing = presenter == Some(other);
            person.outgoing = remote
                .outgoing
                .as_ref()
                .filter(|(id, _)| Some(*id) == stream && person.connected)
                .map(|(_, video)| video.clone());
            if person.connected && !c.remembered {
                discovery.connected(c.ip);
                c.remembered = network.verified.try_send(c.ip).is_ok();
            }
            state.participants.push(person);
            if sample && !remote.report.is_null() {
                state.stats.push(format!(
                    "{} · {}",
                    remote.person.name,
                    summary(&remote.report)
                ));
                trial.record(began.elapsed(), 10, &state, remote.report.clone());
            }
        }
        updates.send_replace(state.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sender_stats_require_new_frames_and_use_outbound_measurements() {
        let id = Uuid::new_v4();
        let mut stats = SenderStats {
            stream: Some(id),
            ..Default::default()
        };
        let mut report = serde_json::json!({
            "videoIn": {"codec":"video/AV1"},
            "videoOut": {"encoded":12, "width":1920, "height":1080, "fps":59.8,
                "codec":"video/H264", "bitrateBps":3200000}
        });
        assert!(stats.sample(&report).is_none());
        assert!(stats.sample(&report).is_none());
        report["videoOut"]["encoded"] = 13.into();
        let (stream, video) = stats.sample(&report).unwrap();
        assert_eq!(stream, id);
        assert_eq!((video.width, video.height), (1920, 1080));
        assert_eq!(video.fps, Some(59.8));
        assert_eq!(video.codec, Some(VideoCodec::H264));
        assert_eq!(video.bps, Some(3200000.));
        report["videoOut"]["bitrateBps"] = Value::Null;
        assert!(stats.sample(&report).unwrap().1.bps.is_none());
        assert!(SenderStats::default().sample(&report).is_none());
    }
    #[test]
    fn deterministic_presenter() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert_eq!(winner(a, true, Some(b)), Some(a));
        assert_eq!(winner(b, true, Some(a)), Some(a));
        assert_eq!(winner(a, false, Some(b)), Some(b));
    }
    #[test]
    fn missing_metrics_are_unknown() {
        assert!(summary(&Value::Null).contains("RTT –"));
    }
}
