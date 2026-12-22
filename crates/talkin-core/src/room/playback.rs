use super::*;
use crate::video::{Adapt, Target};
use serde_json::json;
use talkin_network::SwitchId;

pub(super) enum Command {
    Share(Option<Uuid>, bool),
    Software(Uuid),
    Select(Uuid, VideoPreferences),
}
#[derive(Default)]
struct Viewer {
    stream: Option<Uuid>,
    revision: u32,
    confirmed: VideoPreferences,
    state: VideoPlaybackState,
}
impl Viewer {
    fn apply(&mut self, stream: Uuid, revision: u32, profile: Option<VideoProfile>) {
        if self.stream != Some(stream) || self.revision != revision {
            return;
        }
        self.state.pending = false;
        self.state.failed = profile.is_none();
        if let Some(profile) = profile {
            self.state.applied = Some(profile);
            self.confirmed = self.state.preferences;
        } else {
            self.state.preferences = self.confirmed;
        }
    }
    fn update(&mut self, report: &Value) {
        let video = &report["videoIn"];
        self.state.width = video["width"].as_u64().unwrap_or_default() as u32;
        self.state.height = video["height"].as_u64().unwrap_or_default() as u32;
        self.state.fps = video["fps"].as_f64();
        self.state.codec = video["codec"].as_str().and_then(VideoCodec::from_mime);
    }
}
struct Change {
    target: Target,
    previous: Option<VideoCodec>,
    restoring: bool,
    since: Instant,
    checking: bool,
}
pub(super) struct Playback<'a> {
    peer: &'a Peer,
    tx: &'a mpsc::Sender<Signal>,
    initiator: bool,
    available: Vec<VideoCodec>,
    viewer: Viewer,
    stream: Option<Uuid>,
    revision: u32,
    current: Option<Target>,
    change: Option<Change>,
    // Only the original initiator may have an outstanding local offer.
    offered: Option<(SwitchId, Instant)>,
    waiting: Option<SwitchId>,
    queued: Option<(u32, VideoPreferences)>,
    initialized: bool,
    software: bool,
    av1: bool,
    adapt: Adapt,
    sampled: Instant,
}
impl<'a> Playback<'a> {
    pub fn new(peer: &'a Peer, tx: &'a mpsc::Sender<Signal>, initiator: bool) -> Self {
        Self {
            peer,
            tx,
            initiator,
            available: vec![],
            viewer: Viewer::default(),
            stream: None,
            revision: 0,
            current: None,
            change: None,
            offered: None,
            waiting: None,
            queued: None,
            initialized: false,
            software: false,
            av1: true,
            adapt: Adapt::default(),
            sampled: Instant::now(),
        }
    }
    pub fn snapshot(&self) -> Option<VideoPlaybackState> {
        self.viewer.stream.map(|_| self.viewer.state.clone())
    }
    pub fn command(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Share(stream, av1) => {
                self.av1 = av1;
                self.peer.sharing(false);
                self.waiting = None;
                self.queued = None;
                self.initialized = false;
                self.stream = stream;
                self.software = false;
                self.current = None;
                self.change = None;
                self.revision = 0;
                self.adapt = Adapt::default();
                self.tx.try_send(Signal::Sharing(stream))?;
            }
            Command::Software(stream) if self.stream == Some(stream) => {
                self.software = true;
                self.queued = Some((
                    self.queued.map_or(self.revision, |p| p.0),
                    crate::recovery::low(),
                ));
            }
            Command::Select(stream, preferences)
                if self.viewer.stream == Some(stream) && !self.viewer.state.pending =>
            {
                self.viewer.revision += 1;
                self.viewer.state.preferences = preferences;
                self.viewer.state.pending = true;
                self.viewer.state.failed = false;
                self.tx.try_send(Signal::Preferences {
                    stream,
                    revision: self.viewer.revision,
                    preferences,
                })?;
            }
            _ => {}
        }
        Ok(())
    }
    fn ack(&self, ok: bool) -> Result<()> {
        if let Some(stream) = self.stream {
            self.tx.try_send(Signal::Applied {
                stream,
                revision: self.revision,
                profile: self.current.as_ref().filter(|_| ok).map(Target::profile),
            })?;
        }
        Ok(())
    }
    async fn offer_codec(&mut self, id: SwitchId) -> Result<()> {
        ensure!(
            self.offered.is_none() && self.available.contains(&id.codec),
            "invalid switch"
        );
        if let Err(error) = self.peer.switch(id).await {
            let _ = self.peer.rollback().await;
            if let Some(previous) = self.peer.negotiated() {
                let _ = self.peer.prefer(previous);
            }
            return Err(error);
        }
        self.offered = Some((id, Instant::now()));
        Ok(())
    }
    async fn negotiate(&mut self, codec: VideoCodec) -> Result<()> {
        let id = SwitchId {
            stream: self.stream.context("share")?,
            revision: self.revision,
            attempt: Uuid::new_v4(),
            codec,
        };
        if self.initiator {
            self.offer_codec(id).await?;
        } else {
            self.tx.try_send(Signal::Switch(id))?;
        }
        self.waiting = Some(id);
        Ok(())
    }
    async fn answer(&mut self, id: SwitchId, ok: bool) -> Result<()> {
        if self.waiting == Some(id) {
            self.waiting = None;
            self.finish(ok).await
        } else if self.initiator {
            self.tx.try_send(Signal::Switched(id, ok))?;
            Ok(())
        } else {
            Ok(())
        }
    }
    async fn begin(&mut self, target: Target) -> Result<()> {
        let previous = self.peer.negotiated();
        let codec = target.codec;
        self.change = Some(Change {
            target,
            previous,
            restoring: false,
            since: Instant::now(),
            checking: false,
        });
        if previous == Some(codec) {
            if self.configure(false).is_err() {
                self.change = None;
                self.ack(false)?;
            }
            return Ok(());
        }
        if let Some(stream) = self.stream {
            self.tx.try_send(Signal::Applying {
                stream,
                revision: self.revision,
            })?;
        }
        if self.negotiate(codec).await.is_err() {
            self.change = None;
            self.ack(false)?;
        }
        Ok(())
    }
    fn configure(&mut self, check: bool) -> Result<()> {
        let Some(change) = self.change.as_mut() else {
            return Ok(());
        };
        let target = &change.target;
        self.peer.quality(target.profile(), target.manual())?;
        self.peer.sharing(true);
        if check {
            change.checking = true;
            change.since = Instant::now();
            Ok(())
        } else {
            self.commit()
        }
    }
    fn commit(&mut self) -> Result<()> {
        self.current = self.change.take().map(|c| c.target);
        self.adapt = Adapt::default();
        self.sampled = Instant::now();
        self.ack(true)
    }
    async fn finish(&mut self, ok: bool) -> Result<()> {
        let Some(change) = self.change.as_ref() else {
            return Ok(());
        };
        if !change.restoring {
            if ok
                && self.peer.negotiated() == Some(change.target.codec)
                && self.configure(true).is_ok()
            {
                return Ok(());
            }
            let change = self.change.as_mut().unwrap();
            if let Some(old) = change.previous {
                change.restoring = true;
                change.checking = false;
                change.since = Instant::now();
                if self.negotiate(old).await.is_ok() {
                    return Ok(());
                }
            }
        }
        self.change = None;
        if let Some(old) = &self.current {
            self.peer.quality(old.profile(), old.manual())?;
        }
        self.ack(false)
    }
    pub async fn signal(&mut self, signal: Signal, connected: bool) -> Result<()> {
        match signal {
            Signal::Capabilities(codecs) => {
                ensure!(codecs.len() <= 4, "capabilities");
                self.available = self
                    .peer
                    .available()
                    .into_iter()
                    .filter(|v| codecs.contains(v))
                    .collect();
                self.viewer.state.available = self.available.clone();
            }
            Signal::Sharing(stream) => {
                self.viewer = Viewer {
                    stream,
                    ..Default::default()
                };
                if let Some(id) = stream {
                    self.viewer.state.stream = id.to_string();
                    self.viewer.state.available = self.available.clone();
                    self.viewer.state.pending = true;
                }
            }
            Signal::Preferences {
                stream,
                revision,
                preferences,
            } => {
                if self.stream == Some(stream)
                    && revision > self.revision
                    && self.queued.is_none_or(|(r, _)| revision > r)
                {
                    self.queued = Some((
                        revision,
                        if self.software {
                            crate::recovery::low()
                        } else {
                            preferences
                        },
                    ));
                }
            }
            Signal::Applying { stream, revision } => {
                if self.viewer.stream == Some(stream) && self.viewer.revision == revision {
                    self.viewer.state.pending = true;
                }
            }
            Signal::Applied {
                stream,
                revision,
                profile,
            } => self.viewer.apply(stream, revision, profile),
            Signal::Switch(id) if self.initiator => {
                if self.viewer.stream != Some(id.stream)
                    || id.revision > self.viewer.revision
                    || self.offer_codec(id).await.is_err()
                {
                    self.tx.try_send(Signal::Switched(id, false))?;
                }
            }
            Signal::VideoOffer(id, _) if !self.initiator && connected => {
                let expected = self.waiting == Some(id)
                    || (self.viewer.stream == Some(id.stream)
                        && id.revision <= self.viewer.revision);
                if !expected
                    || !self.available.contains(&id.codec)
                    || self.peer.signal(signal).await.is_err()
                {
                    let _ = self.peer.rollback().await;
                    self.tx.try_send(Signal::Switched(id, false))?;
                }
            }
            Signal::VideoAnswer(id, _) if self.initiator => {
                if self.offered.is_some_and(|(active, _)| active == id) {
                    self.offered = None;
                    let applied = self.peer.signal(signal).await.is_ok();
                    if !applied {
                        let _ = self.peer.rollback().await;
                    }
                    self.answer(id, applied && self.peer.negotiated() == Some(id.codec))
                        .await?;
                }
            }
            Signal::Switched(id, ok) if !self.initiator => {
                self.answer(id, ok).await?;
            }
            Signal::Switched(id, false) if self.initiator => {
                if self.offered.is_some_and(|(active, _)| active == id) {
                    self.offered = None;
                    let _ = self.peer.rollback().await;
                    self.answer(id, false).await?;
                }
            }
            _ => bail!("sequence"),
        }
        Ok(())
    }
    pub async fn tick(&mut self, report: &mut Value) -> Result<()> {
        self.viewer.update(report);
        if let Some((id, since)) = self.offered {
            if since.elapsed() > Duration::from_secs(7) {
                self.offered = None;
                let _ = self.peer.rollback().await;
                self.answer(id, false).await?;
            }
        }
        if self.viewer.stream.is_some() {
            report["playback"] =
                json!({"selected":self.viewer.confirmed,"applied":self.viewer.state.applied});
        }

        if self.stream.is_none() {
            return Ok(());
        }
        if let Some(change) = &self.change {
            if change.checking {
                let actual = report["videoOut"]["codec"]
                    .as_str()
                    .and_then(VideoCodec::from_mime);
                if actual == Some(change.target.codec) {
                    self.commit()?;
                } else if change.since.elapsed() > Duration::from_secs(3) {
                    if actual.is_some()
                        && report["videoOut"]["bitrateBps"]
                            .as_f64()
                            .is_some_and(|b| b > 0.)
                    {
                        self.finish(false).await?;
                    } else {
                        // A paused desktop need not produce a frame during the switch.
                        self.commit()?;
                    }
                }
            } else if change.since.elapsed() > Duration::from_secs(8) {
                self.waiting = None;
                self.finish(false).await?;
            }
            return Ok(());
        }
        if self.offered.is_some() {
            return Ok(());
        }
        // Keep the receiver's explicit choices intact. Auto can skip an
        // unsupported NVENC AV1 profile without requesting CPU consent.
        let automatic: Vec<_> = self
            .available
            .iter()
            .copied()
            .filter(|c| self.av1 || *c != VideoCodec::Av1)
            .collect();
        if let Some((revision, preferences)) = self.queued.take() {
            self.revision = revision;
            if let Some(target) = Target::select(
                preferences,
                if preferences.codec == VideoCodec::Auto {
                    &automatic
                } else {
                    &self.available
                },
                self.current.as_ref(),
            ) {
                self.begin(target).await?;
            } else {
                self.ack(false)?;
            }
        } else if self.software {
            return Ok(());
        } else if let Some(current) = &self.current {
            report["adaptation"] = json!({"selected":current.preferences,"applied":current.profile(),"reason":current.reason});
            if self.sampled.elapsed() >= Duration::from_secs(1) {
                self.sampled = Instant::now();
                if let Some(target) = self.adapt.sample(current, &self.available, report) {
                    self.begin(target).await?;
                }
            }
        } else if !self.initialized {
            self.initialized = true;
            if let Some(target) = Target::select(VideoPreferences::default(), &automatic, None) {
                self.begin(target).await?;
            } else {
                self.ack(false)?;
            }
        }
        Ok(())
    }
}
#[test]
fn rejects_stale_responses_and_restores_selection() {
    let stream = Uuid::new_v4();
    let mut viewer = Viewer {
        stream: Some(stream),
        revision: 2,
        ..Default::default()
    };
    viewer.state.pending = true;
    viewer.state.preferences.codec = VideoCodec::Av1;
    viewer.apply(stream, 1, None);
    viewer.apply(Uuid::new_v4(), 2, None);
    assert!(viewer.state.pending);
    viewer.apply(stream, 2, None);
    assert!(viewer.state.failed);
    assert_eq!(viewer.state.preferences, VideoPreferences::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use libwebrtc::prelude::PeerConnectionFactory;

    // Exercise the real offer/answer state machine with no device, socket or timer dependency.
    // Never forward gathered ICE candidates outside this process.
    async fn next(rx: &mut mpsc::Receiver<Signal>) -> Signal {
        loop {
            let message = timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            if !matches!(message, Signal::Ice { .. }) {
                return message;
            }
        }
    }
    #[tokio::test]
    async fn switch_in_both_roles_and_rollback() -> Result<()> {
        for initiator in [true, false] {
            let factory = PeerConnectionFactory::with_zero_playout_delay();
            let (atx, mut arx) = mpsc::channel(32);
            let (btx, mut brx) = mpsc::channel(32);
            let a = talkin_rtc::synthetic(&factory, atx.clone())?;
            let b = talkin_rtc::synthetic(&factory, btx.clone())?;
            let (offer, answer, offers, answers) = if initiator {
                (&a, &b, &mut arx, &mut brx)
            } else {
                (&b, &a, &mut brx, &mut arx)
            };
            offer.offer().await?;
            answer.signal(next(offers).await).await?;
            offer.signal(next(answers).await).await?;
            let mut sender = Playback::new(&a, &atx, initiator);
            let mut viewer = Playback::new(&b, &btx, !initiator);
            sender
                .signal(Signal::Capabilities(b.available()), true)
                .await?;
            viewer
                .signal(Signal::Capabilities(a.available()), true)
                .await?;
            let stream = Uuid::new_v4();
            sender.command(Command::Share(Some(stream), true))?;
            viewer.signal(next(&mut arx).await, true).await?;
            sender.tick(&mut json!({})).await?;
            viewer.signal(next(&mut arx).await, true).await?;
            let original = viewer.snapshot().unwrap().applied.unwrap();
            let Some(codec) = a.available().into_iter().find(|c| *c != original.codec) else {
                continue;
            };
            let preferences = VideoPreferences {
                quality: VideoQuality::P1080x60,
                codec,
            };
            for reject in [true, false] {
                viewer.command(Command::Select(stream, preferences))?;
                sender.signal(next(&mut brx).await, true).await?;
                sender.tick(&mut json!({})).await?;
                viewer.signal(next(&mut arx).await, true).await?;
                for round in 0..=usize::from(reject) {
                    if !initiator {
                        viewer.signal(next(&mut arx).await, true).await?;
                    }
                    let (initiating, responding, offers, answers) = if initiator {
                        (&mut sender, &mut viewer, &mut arx, &mut brx)
                    } else {
                        (&mut viewer, &mut sender, &mut brx, &mut arx)
                    };
                    let msg = next(offers).await;
                    let Signal::VideoOffer(id, _) = msg else {
                        panic!("expected video offer")
                    };
                    if reject && round == 0 {
                        initiating.signal(Signal::Switched(id, false), true).await?;
                    } else {
                        responding.signal(msg, true).await?;
                        initiating.signal(next(answers).await, true).await?;
                    }
                    if !initiator {
                        sender.signal(next(&mut brx).await, true).await?;
                    }
                }
                if !reject {
                    sender
                        .tick(&mut json!({"videoOut":{"codec":format!("{codec:?}")}}))
                        .await?;
                }
                viewer.signal(next(&mut arx).await, true).await?;
                let state = viewer.snapshot().unwrap();
                assert_eq!(state.failed, reject);
                assert_eq!(
                    state.applied.unwrap().codec,
                    if reject { original.codec } else { codec }
                );
                assert_eq!(a.negotiated(), Some(state.applied.unwrap().codec));
            }
            viewer
                .signal(Signal::Sharing(Some(Uuid::new_v4())), true)
                .await?;
            assert_eq!(
                viewer.snapshot().unwrap().preferences,
                VideoPreferences::default()
            );
        }
        Ok(())
    }
}
