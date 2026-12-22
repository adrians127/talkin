//! Shared device engine with independent peer connections. One session task drives offer and signal in order.
//! Only pass signals from the approved, IP-filtered talkin-network link here.

mod fanout;
pub use fanout::Fanout;
use std::sync::{atomic::Ordering, Arc};
pub use talkin_network::VideoCodec;
use talkin_network::VideoProfile;
mod metrics;
mod negotiation;

use anyhow::{ensure, Context, Result};
use futures_util::StreamExt;
use libwebrtc::{
    peer_connection_factory::native::PeerConnectionFactoryExt, prelude::*,
    video_source::native::NativeVideoSource, video_stream::native::NativeVideoStream,
};
use serde_json::Value;
use talkin_network::{Signal, SwitchId};
use tokio::{sync::mpsc, task::JoinHandle};

struct Devices(PeerConnectionFactory);

impl Drop for Devices {
    fn drop(&mut self) {
        self.0.set_adm_recording_enabled(false);
        self.0.release_platform_adm();
    }
}

pub struct Peer {
    pc: PeerConnection,
    microphone: RtcAudioTrack,
    screen: RtcVideoTrack,
    sink: Arc<fanout::Sink>,
    codecs: Vec<RtpCodecCapability>,
    renderer: JoinHandle<()>,
    tx: mpsc::Sender<Signal>,
    ptime_ms: u16,
    metrics: metrics::Metrics,
}

/// Construct lazily for the first peer. Keep recording off until the room
/// has a connected listener and microphone permission.
pub struct Media {
    microphone: RtcAudioTrack,
    source: Fanout,
    devices: Devices,
}

#[cfg(windows)]
fn video_source() -> NativeVideoSource {
    NativeVideoSource::new_encoded(VideoResolution {
        width: 2560,
        height: 1440,
    })
}

#[cfg(not(windows))]
fn video_source() -> NativeVideoSource {
    let source = NativeVideoSource::new(
        VideoResolution {
            width: 2560,
            height: 1440,
        },
        true,
    );
    // End the source's automatic black-frame warmup before attaching a track.
    // This avoids continuously encoding a placeholder in voice-only calls.
    source.capture_frame(&VideoFrame::new(
        VideoRotation::VideoRotation0,
        I420Buffer::new_black(16, 16),
    ));

    source
}

impl Media {
    pub fn open() -> Result<Self> {
        let factory = PeerConnectionFactory::with_zero_playout_delay();
        factory.set_adm_recording_enabled(false);
        ensure!(factory.acquire_platform_adm(), "Audio unavailable");
        factory.set_adm_playout_enabled(true);
        let microphone = factory.create_device_audio_track("microphone");
        microphone.set_enabled(false);
        Ok(Self {
            devices: Devices(factory),
            microphone,
            source: Fanout::default(),
        })
    }

    pub fn mode(&self, send: u8, receive: u8, ssrc: u32) {
        self.devices.0.video_mode(send, receive, ssrc);
    }
    pub fn video_status(&self) -> u32 {
        self.devices.0.video_status()
    }
    pub fn source(&self) -> Fanout {
        self.source.clone()
    }
    pub fn record(&self, on: bool) -> bool {
        let factory = &self.devices.0;
        if on {
            // The ADM proxy treats StartRecording as a no-op while disabled.
            // Reinitialize explicitly after negotiation or a previous mute.
            factory.set_adm_recording_enabled(true);
            if factory.recording_devices() > 0
                && factory.init_recording()
                && factory.start_recording()
            {
                self.microphone.set_enabled(true);
                return true;
            }
        }
        self.microphone.set_enabled(false);
        factory.stop_recording();
        factory.set_adm_recording_enabled(false);
        false
    }

    pub fn peer(
        &self,
        tx: mpsc::Sender<Signal>,
        render: impl Fn(BoxVideoFrame) + Send + Sync + 'static,
    ) -> Result<Peer> {
        let peer = Peer::build(
            &self.devices.0,
            self.microphone.clone(),
            video_source(),
            tx,
            10,
            render,
        )?;
        self.source.attach(&peer.sink);
        Ok(peer)
    }
}

impl Peer {
    fn build(
        factory: &PeerConnectionFactory,
        microphone: RtcAudioTrack,
        source: NativeVideoSource,
        tx: mpsc::Sender<Signal>,
        ptime_ms: u16,
        render: impl Fn(BoxVideoFrame) + Send + Sync + 'static,
    ) -> Result<Self> {
        tokio::runtime::Handle::try_current()?;
        let mut config = RtcConfiguration::default();
        config.continual_gathering_policy = ContinualGatheringPolicy::GatherOnce;
        let pc = factory.create_peer_connection(config)?;
        let screen = factory.create_video_track("screen", source.clone());
        screen.set_enabled(false);
        negotiation::configure(factory, &pc, &microphone, &screen)?;

        let ice_tx = tx.clone();
        pc.on_ice_candidate(Some(Box::new(move |ice| {
            let candidate = ice.to_string();
            // The transport performs the authoritative LAN check. Discard
            // TCP and IPv6 here so they do not fill its bounded send queue.
            let mut fields = candidate.split_ascii_whitespace();
            if fields.nth(2) != Some("udp")
                || fields
                    .nth(1)
                    .and_then(|ip| ip.parse::<std::net::Ipv4Addr>().ok())
                    .is_none()
            {
                return;
            }
            if let Ok(index) = ice.sdp_mline_index().try_into() {
                // Never block WebRTC's signaling thread waiting for TCP.
                let _ = ice_tx.try_send(Signal::Ice {
                    candidate,
                    mid: ice.sdp_mid(),
                    index,
                });
            }
        })));

        let (track_tx, mut track_rx) = mpsc::channel(1);
        pc.on_track(Some(Box::new(move |event| {
            if let MediaStreamTrack::Video(track) = event.track {
                let _ = track_tx.try_send(track);
            }
        })));
        let renderer = tokio::spawn(async move {
            if let Some(track) = track_rx.recv().await {
                // NativeVideoStream keeps the latest frame and drops stale frames.
                let mut stream = NativeVideoStream::new(track);
                while let Some(frame) = stream.next().await {
                    render(frame);
                }
            }
        });
        Ok(Self {
            pc,
            microphone,
            screen,
            sink: Arc::new(fanout::Sink {
                source,
                height: 0.into(),
                #[cfg(windows)]
                view: Default::default(),
            }),
            codecs: negotiation::video_codecs(factory),
            renderer,
            tx,
            ptime_ms,
            metrics: metrics::Metrics::new(factory),
        })
    }

    pub fn source(&self) -> NativeVideoSource {
        self.sink.source.clone()
    }

    pub fn mute(&self, muted: bool) {
        self.microphone.set_enabled(!muted);
    }

    pub fn transmit(&self, active: bool) -> Result<()> {
        for sender in self.pc.senders() {
            let mut params = sender.parameters();
            for encoding in &mut params.encodings {
                encoding.active = active;
            }
            sender.set_parameters(params)?;
        }
        Ok(())
    }

    pub fn available(&self) -> Vec<VideoCodec> {
        VideoCodec::ALL
            .into_iter()
            .filter(|v| {
                self.codecs
                    .iter()
                    .any(|c| VideoCodec::from_mime(&c.mime_type) == Some(*v))
            })
            .collect()
    }
    pub fn prefer(&self, codec: VideoCodec) -> Result<()> {
        ensure!(self.available().contains(&codec), "Unavailable codec");
        let codecs = self
            .codecs
            .iter()
            .filter(|c| {
                VideoCodec::from_mime(&c.mime_type) == Some(codec)
                    || c.mime_type.eq_ignore_ascii_case("video/rtx")
            })
            .cloned()
            .collect();
        self.pc
            .transceivers()
            .into_iter()
            .find(|t| matches!(t.sender().track(), Some(MediaStreamTrack::Video(_))))
            .context("Video track")?
            .set_codec_preferences(codecs)?;
        Ok(())
    }
    pub fn quality(&self, profile: VideoProfile, manual: bool) -> Result<()> {
        let sender = self
            .pc
            .senders()
            .into_iter()
            .find(|s| matches!(s.track(), Some(MediaStreamTrack::Video(_))))
            .context("Video sender")?;
        let mut params = sender.parameters();
        params.set_degradation_preference(if manual {
            DegradationPreference::MaintainFramerateAndResolution
        } else {
            DegradationPreference::Balanced
        });
        for encoding in &mut params.encodings {
            encoding.max_framerate = Some(profile.fps.into());
        }
        sender.set_parameters(params)?;
        #[cfg(windows)]
        self.sink.configure(Some(profile));
        self.sink.height.store(profile.height, Ordering::Release);
        Ok(())
    }
    pub async fn rollback(&self) -> Result<()> {
        match self.pc.signaling_state() {
            SignalingState::HaveLocalOffer => {
                self.pc
                    .set_local_description(SessionDescription::parse("", SdpType::Rollback)?)
                    .await?
            }
            SignalingState::HaveRemoteOffer => {
                self.pc
                    .set_remote_description(SessionDescription::parse("", SdpType::Rollback)?)
                    .await?
            }
            _ => {}
        }
        Ok(())
    }
    pub fn sharing(&self, enabled: bool) {
        if !enabled {
            #[cfg(windows)]
            self.sink.configure(None);
            self.sink.height.store(0, Ordering::Release);
        }
        self.screen.set_enabled(enabled);
    }

    pub fn close(&self) {
        self.pc.close();
    }
    pub fn state(&self) -> &'static str {
        match self.pc.connection_state() {
            PeerConnectionState::New | PeerConnectionState::Connecting => "connecting",
            PeerConnectionState::Connected => "connected",
            PeerConnectionState::Disconnected => "disconnected",
            PeerConnectionState::Failed => "failed",
            PeerConnectionState::Closed => "closed",
        }
    }

    /// Validate the ICE transport actually selected by WebRTC, independently
    /// of the signaling filters. Candidate addresses never reach the report.
    pub async fn verified_stats(
        &self,
        local: std::net::Ipv4Addr,
        remote: std::net::Ipv4Addr,
    ) -> Result<Value> {
        use libwebrtc::stats::RtcStats;
        let stats = self.pc.get_stats().await?;
        let mut verified = false;
        for item in &stats {
            let RtcStats::Transport(transport) = item else {
                continue;
            };
            let selected = &transport.transport.selected_candidate_pair_id;
            if selected.is_empty() {
                continue;
            }
            let pair = stats
                .iter()
                .find_map(|s| match s {
                    RtcStats::CandidatePair(p) if p.rtc.id == *selected => Some(&p.candidate_pair),
                    _ => None,
                })
                .context("Missing ICE pair")?;
            let local_candidate = stats
                .iter()
                .find_map(|s| match s {
                    RtcStats::LocalCandidate(c) if c.rtc.id == pair.local_candidate_id => {
                        Some(&c.local_candidate)
                    }
                    _ => None,
                })
                .context("Missing local ICE candidate")?;
            ensure!(
                local_candidate.protocol.eq_ignore_ascii_case("udp")
                    && local_candidate.address == local.to_string(),
                "Unexpected local ICE interface"
            );
            let remote_candidate = stats
                .iter()
                .find_map(|s| match s {
                    RtcStats::RemoteCandidate(c) if c.rtc.id == pair.remote_candidate_id => {
                        Some(&c.remote_candidate)
                    }
                    _ => None,
                })
                .context("Missing remote ICE candidate")?;
            // WebRTC redacts the remote address for peer-reflexive candidates.
            // Both ends independently check their own non-redacted local address.
            let redacted = remote_candidate.candidate_type
                == Some(libwebrtc::stats::IceCandidateType::Prflx)
                && remote_candidate.address.is_empty();
            ensure!(
                remote_candidate.protocol.eq_ignore_ascii_case("udp")
                    && (redacted || remote_candidate.address == remote.to_string()),
                "Unexpected remote ICE interface"
            );
            verified = true;
        }
        ensure!(verified, "No selected transport");
        self.metrics.report(&stats)
    }

    pub async fn stats(&self) -> Result<Value> {
        self.metrics.report(&self.pc.get_stats().await?)
    }

    pub async fn offer(&self) -> Result<()> {
        self.send_offer(None).await
    }
    pub async fn switch(&self, id: SwitchId) -> Result<()> {
        self.prefer(id.codec)?;
        self.send_offer(Some(id)).await
    }
    async fn send_offer(&self, id: Option<SwitchId>) -> Result<()> {
        let offer = self
            .pc
            .create_offer(OfferOptions {
                ice_restart: false,
                offer_to_receive_audio: None,
                offer_to_receive_video: None,
            })
            .await?;
        self.publish(offer, id).await
    }

    async fn publish(&self, desc: SessionDescription, id: Option<SwitchId>) -> Result<()> {
        let sdp = negotiation::audio_parameters(&desc.to_string(), self.ptime_ms)?;
        let local = SessionDescription::parse(&sdp, desc.sdp_type())?;
        let message = match (desc.sdp_type(), id) {
            (SdpType::Offer, Some(id)) => Signal::VideoOffer(id, sdp),
            (_, Some(id)) => Signal::VideoAnswer(id, sdp),
            (SdpType::Offer, None) => Signal::Offer(sdp),
            _ => Signal::Answer(sdp),
        };
        // Applying the local description starts asynchronous ICE gathering. Enqueue
        // SDP first so a TCP receiver never sees a candidate before its description.
        let initial = self.pc.current_local_description().is_none();
        if !initial {
            self.pc.set_local_description(local.clone()).await?;
        }
        self.tx
            .send(message)
            .await
            .context("Signaling channel closed")?;
        if initial {
            self.pc.set_local_description(local).await?;
        }
        Ok(())
    }

    // Restrict the shared decoder factory to the selected presenter's
    // primary video SSRC, never a repair or audio stream.
    pub fn video_ssrc(&self) -> Option<u32> {
        let desc = self.pc.current_remote_description()?.to_string();
        desc.split("m=")
            .find(|m| m.starts_with("video "))?
            .lines()
            .find_map(|line| {
                line.strip_prefix("a=ssrc:")?
                    .split_whitespace()
                    .next()?
                    .parse()
                    .ok()
            })
    }

    pub fn negotiated(&self) -> Option<VideoCodec> {
        let desc = self.pc.current_local_description()?;
        let answer = if desc.sdp_type() == SdpType::Answer {
            desc
        } else {
            self.pc.current_remote_description()?
        };
        negotiation::selected(&answer.to_string())
    }
    pub async fn signal(&self, signal: Signal) -> Result<()> {
        let id = if let Signal::VideoOffer(id, _) = &signal {
            Some(*id)
        } else {
            None
        };
        match signal {
            Signal::Offer(sdp) | Signal::VideoOffer(_, sdp) => {
                self.pc
                    .set_remote_description(SessionDescription::parse(&sdp, SdpType::Offer)?)
                    .await?;
                self.publish(self.pc.create_answer(AnswerOptions::default()).await?, id)
                    .await?;
            }
            Signal::Answer(sdp) | Signal::VideoAnswer(_, sdp) => {
                self.pc
                    .set_remote_description(SessionDescription::parse(&sdp, SdpType::Answer)?)
                    .await?;
            }
            Signal::Ice {
                candidate,
                mid,
                index,
            } => {
                self.pc
                    .add_ice_candidate(IceCandidate::parse(&mid, index.try_into()?, &candidate)?)
                    .await?;
            }
            Signal::Bye => self.pc.close(),
            _ => {} // handled by the session manager
        }
        Ok(())
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.renderer.abort();
        self.pc.on_track(None);
        self.pc.on_ice_candidate(None);
        self.pc.close();
    }
}

#[cfg(test)]
mod tests;

#[cfg(feature = "test-peer")]
pub fn synthetic(factory: &PeerConnectionFactory, tx: mpsc::Sender<Signal>) -> Result<Peer> {
    use libwebrtc::audio_source::native::NativeAudioSource;
    let audio = NativeAudioSource::new(AudioSourceOptions::default(), 48000, 1, 20);
    Peer::build(
        factory,
        factory.create_audio_track("test", audio),
        video_source(),
        tx,
        10,
        drop,
    )
}
