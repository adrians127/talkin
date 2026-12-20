use std::{collections::BTreeSet, sync::Mutex, time::Instant};

use anyhow::{anyhow, Result};
use libwebrtc::{prelude::*, stats::RtcStats};
use serde_json::{json, Value};

pub(crate) struct Metrics {
    capabilities: Value,
    previous: Mutex<Option<(Instant, Value)>>,
}

impl Metrics {
    pub fn new(factory: &PeerConnectionFactory) -> Self {
        let hardware = factory
            .video_encoder_codecs(VideoEncoderBackend::Hardware)
            .into_iter()
            .map(|codec| codec.as_str())
            .collect::<Vec<_>>();
        let decoders = factory
            .get_rtp_receiver_capabilities(MediaType::Video)
            .codecs
            .into_iter()
            .map(|c| c.mime_type.to_ascii_lowercase())
            .filter(|mime| {
                matches!(
                    mime.as_str(),
                    "video/h264" | "video/av1" | "video/vp9" | "video/h265"
                )
            })
            .collect::<BTreeSet<_>>();
        Self {
            capabilities: json!({"advertisedEncoders":hardware, "decoders":decoders}),
            previous: Mutex::default(),
        }
    }

    /// Export only transport and codec counters. Never include candidate IPs,
    /// certificates, track IDs or the raw stats dump.
    pub fn report(&self, stats: &[RtcStats]) -> Result<Value> {
        let codec = |id: &str| {
            stats.iter().find_map(|s| match s {
                RtcStats::Codec(c) if c.rtc.id == id => Some(c.codec.mime_type.as_str()),
                _ => None,
            })
        };
        let mut report = self.capabilities.clone();
        for stat in stats {
            match stat {
                RtcStats::CandidatePair(pair) if pair.candidate_pair.nominated => {
                    report["rttMs"] = json!(pair.candidate_pair.current_round_trip_time * 1000.0);
                    report["availableBps"] = json!(pair.candidate_pair.available_outgoing_bitrate);
                }
                RtcStats::MediaSource(track) if track.source.kind == "audio" => {
                    report["inputLevel"] = json!(track.audio.audio_level)
                }
                RtcStats::InboundRtp(track) => {
                    let stream = &track.inbound;
                    report[format!("{}In", track.stream.kind)] = json!({
                        "codec":codec(&track.stream.codec_id),
                        "level":stream.audio_level, "bytes":stream.bytes_received, "packets":track.received.packets_received,
                        "jitterMs":track.received.jitter*1000.0, "lost":track.received.packets_lost,
                        "width":stream.frame_width,"height":stream.frame_height,
                        "fps":stream.frames_per_second, "implementation":stream.decoder_implementation,
                        "powerEfficient":stream.power_efficient_decoder, "decoded":stream.frames_decoded,
                        "dropped":stream.frames_dropped, "samples":stream.total_samples_received,
                    });
                }
                RtcStats::OutboundRtp(track) => {
                    let stream = &track.outbound;
                    report[format!("{}Out", track.stream.kind)] = json!({
                        "codec":codec(&track.stream.codec_id),
                        "bytes":track.sent.bytes_sent, "packets":track.sent.packets_sent,
                        "width":stream.frame_width,"height":stream.frame_height,
                        "fps":stream.frames_per_second, "implementation":stream.encoder_implementation,
                        "powerEfficient":stream.power_efficient_encoder, "encoded":stream.frames_encoded,
                        "totalEncodeMs":stream.total_encode_time*1000., "encodeMs":(stream.frames_encoded > 0).then(|| stream.total_encode_time*1000.0/f64::from(stream.frames_encoded)),
                    });
                }
                _ => {}
            }
        }
        let mut previous = self
            .previous
            .lock()
            .map_err(|_| anyhow!("Metrics lock poisoned"))?;
        let now = Instant::now();
        if let Some((then, last)) = &*previous {
            let seconds = now.duration_since(*then).as_secs_f64();
            for key in ["audioIn", "audioOut", "videoIn", "videoOut"] {
                if let (Some(a), Some(b)) =
                    (last[key]["bytes"].as_u64(), report[key]["bytes"].as_u64())
                {
                    if b >= a && seconds > 0.0 {
                        report[key]["bitrateBps"] = json!(((b - a) as f64 * 8.0 / seconds).round());
                    }
                }
            }
        }
        *previous = Some((now, report.clone()));
        Ok(report)
    }
}
