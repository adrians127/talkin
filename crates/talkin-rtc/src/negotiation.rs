use anyhow::{ensure, Context, Result};
use libwebrtc::{prelude::*, video_codec::VideoCodec};

pub(crate) fn configure(
    factory: &PeerConnectionFactory,
    pc: &PeerConnection,
    microphone: &RtcAudioTrack,
    screen: &RtcVideoTrack,
) -> Result<()> {
    pc.set_bitrate(BitrateSettings {
        min_bitrate_bps: None,
        start_bitrate_bps: Some(20_000_000),
        max_bitrate_bps: Some(40_000_000),
    })?;
    // add_track allows the answering peer to reuse its existing transceivers.
    let voice = pc.add_track(microphone.clone().into(), &["talkin"])?;
    let video = pc.add_track(screen.clone().into(), &["talkin"])?;
    video.set_video_encoder_backend(VideoEncoderBackend::Hardware);
    let mut params = voice.parameters();
    for encoding in &mut params.encodings {
        encoding.max_bitrate = Some(64_000);
        encoding.priority = Priority::High;
    }
    voice.set_parameters(params)?;
    let mut params = video.parameters();
    for encoding in &mut params.encodings {
        encoding.max_bitrate = Some(40_000_000);
        encoding.max_framerate = Some(60.0);
    }
    video.set_parameters(params)?;

    let raw = factory.video_encoder_codecs(VideoEncoderBackend::Auto);
    let hardware = factory.video_encoder_codecs(VideoEncoderBackend::Hardware);
    for transceiver in pc.transceivers() {
        let media = match transceiver.sender().track() {
            Some(MediaStreamTrack::Audio(_)) => MediaType::Audio,
            Some(MediaStreamTrack::Video(_)) => MediaType::Video,
            None => continue,
        };
        let mut codecs = factory.get_rtp_sender_capabilities(media).codecs;
        if media == MediaType::Audio {
            codecs.retain(|c| c.mime_type.eq_ignore_ascii_case("audio/opus"));
        } else {
            // Backend advertisements can include software fallbacks.
            // Prefer H.264 until actual AV1 acceleration is measured.
            codecs.retain(|c| match c.mime_type.to_ascii_lowercase().as_str() {
                "video/av1" => hardware.contains(&VideoCodec::AV1),
                "video/h264" => raw.contains(&VideoCodec::H264),
                "video/vp9" => raw.contains(&VideoCodec::VP9),
                "video/rtx" => true,
                _ => false,
            });
            codecs.sort_by_key(|c| match c.mime_type.to_ascii_lowercase().as_str() {
                "video/av1" => 2,
                "video/h264" => 0,
                "video/vp9" => 1,
                _ => 3,
            });
        }
        ensure!(!codecs.is_empty(), "No compatible {media:?} codecs");
        transceiver.set_codec_preferences(codecs)?;
    }
    Ok(())
}

// The public bindings don't expose writable Opus format parameters. Apply
// packetization only to locally generated SDP. RFC 7587 uses opus/48000/2
// even for mono, with stereo disabled in fmtp.
pub(crate) fn audio_parameters(sdp: &str, ptime: u16) -> Result<String> {
    ensure!(matches!(ptime, 10 | 20), "Invalid packet interval");
    let payload = sdp
        .lines()
        .filter_map(|line| line.strip_prefix("a=rtpmap:")?.split_once(' '))
        .find(|(_, codec)| codec.eq_ignore_ascii_case("opus/48000/2"))
        .context("Missing Opus track")?
        .0;
    let prefix = format!("a=fmtp:{payload} ");
    let mut audio = false;
    let mut applied = false;
    let mut result = String::new();
    for line in sdp.lines() {
        if line.starts_with("m=") {
            audio = line.starts_with("m=audio ");
        }
        if audio && line.starts_with(&prefix) {
            result.push_str(&format!("{prefix}minptime={ptime};stereo=0;sprop-stereo=0;maxaveragebitrate=64000;useinbandfec=1\r\na=ptime:{ptime}\r\na=maxptime:{ptime}\r\n"));
            applied = true;
        } else if !audio || !(line.starts_with("a=ptime:") || line.starts_with("a=maxptime:")) {
            result.push_str(line);
            result.push_str("\r\n");
        }
    }
    ensure!(applied, "Missing Opus parameters");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rewrites_opus_in_audio_section() {
        let sdp = "m=audio 9 RTP/SAVPF 98\na=rtpmap:98 opus/48000/2\na=ptime:30\na=fmtp:98 minptime=10\nm=video 9 RTP/SAVPF 98\na=fmtp:98 profile-id=0\n";
        for ms in [10, 20] {
            let modified = audio_parameters(sdp, ms).unwrap();
            assert!(modified.contains(&format!("a=ptime:{ms}\r\n")));
            assert!(modified.contains("maxaveragebitrate=64000"));
            assert!(!modified.contains("ptime:30"));
            assert!(modified.ends_with("a=fmtp:98 profile-id=0\r\n"));
            assert_eq!(audio_parameters(&modified, ms).unwrap(), modified);
        }
        assert!(audio_parameters(sdp, 30).is_err());
        assert!(audio_parameters("m=audio 9 RTP/SAVPF 8", 10).is_err());
    }
}
