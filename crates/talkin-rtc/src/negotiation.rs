use anyhow::{ensure, Context, Result};
use libwebrtc::{prelude::*, video_codec::VideoCodec as NativeCodec};

pub(crate) fn video_codecs(factory: &PeerConnectionFactory) -> Vec<RtpCodecCapability> {
    let raw = factory.video_encoder_codecs(VideoEncoderBackend::Auto);
    let dec = factory
        .get_rtp_receiver_capabilities(MediaType::Video)
        .codecs;
    let mut codecs = factory.get_rtp_sender_capabilities(MediaType::Video).codecs;
    codecs.retain(|c| {
        let mime = &c.mime_type;
        mime.eq_ignore_ascii_case("video/rtx")
            || (dec.iter().any(|d| d.mime_type.eq_ignore_ascii_case(mime))
                && mime
                    .split_once('/')
                    .and_then(|(_, name)| name.parse::<NativeCodec>().ok())
                    .is_some_and(|codec| raw.contains(&codec))
                && talkin_network::VideoCodec::from_mime(mime).is_some())
    });
    codecs.sort_by_key(|c| {
        talkin_network::VideoCodec::ALL
            .iter()
            .position(|v| Some(*v) == talkin_network::VideoCodec::from_mime(&c.mime_type))
            .unwrap_or(4)
    });
    codecs
}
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
    #[cfg(not(windows))]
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
        encoding.max_framerate = Some(120.0);
    }
    video.set_parameters(params)?;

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
            codecs = video_codecs(factory);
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

pub fn selected(sdp: &str) -> Option<talkin_network::VideoCodec> {
    let mut lines = sdp.lines();
    let mut media = lines
        .find_map(|l| l.strip_prefix("m=video "))?
        .split_whitespace();
    if media.next()? == "0" {
        return None;
    }
    let prefix = format!("a=rtpmap:{} ", media.nth(1)?);
    let name = lines
        .take_while(|l| !l.starts_with("m="))
        .find_map(|l| l.strip_prefix(&prefix))?;
    talkin_network::VideoCodec::from_mime(name.split('/').next()?)
}
#[test]
fn negotiated_video_follows_answer_payload_order() {
    assert_eq!(
        selected("m=video 9 RTP/SAVPF 98 99\na=rtpmap:99 H264/90000\na=rtpmap:98 VP9/90000"),
        Some(talkin_network::VideoCodec::Vp9)
    );
    assert_eq!(
        selected("m=video 0 RTP/SAVPF 98\na=rtpmap:98 VP9/90000"),
        None
    );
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
