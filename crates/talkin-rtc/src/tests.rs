use super::*;
use libwebrtc::audio_source::native::NativeAudioSource;
use tokio::time::{interval, timeout, Duration};

#[tokio::test]
async fn native_media_loopback() -> Result<()> {
    for ptime in [10, 20] {
        timeout(Duration::from_secs(8), loopback(ptime, 320, 180, 1)).await??;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "On-demand synthetic performance probe"]
async fn probe_1440p60() -> Result<()> {
    timeout(Duration::from_secs(20), loopback(10, 2560, 1440, 5)).await?
}

async fn loopback(ptime: u16, width: u32, height: u32, seconds: u64) -> Result<()> {
    let a_factory = PeerConnectionFactory::with_zero_playout_delay();
    let b_factory = PeerConnectionFactory::with_zero_playout_delay();
    let lan = talkin_network::interfaces()?
        .into_iter()
        .next()
        .context("Connect to a private LAN for the ICE policy test")?;
    let lan_ip = lan.ip;
    let (mut host, mut guest) = talkin_network::test_pair(lan).await?;
    let (render_tx, mut render_rx) = mpsc::channel(1);

    // Keep the entire test on one machine. Never open real devices.
    let a_source = NativeAudioSource::new(AudioSourceOptions::default(), 48000, 1, 20);
    let b_source = NativeAudioSource::new(AudioSourceOptions::default(), 48000, 1, 20);
    let a = Peer::build(
        &a_factory,
        a_factory.create_audio_track("a", a_source.clone()),
        video_source(),
        host.tx,
        ptime,
        drop,
    )?;
    let b = Peer::build(
        &b_factory,
        b_factory.create_audio_track("b", b_source.clone()),
        video_source(),
        guest.tx,
        ptime,
        move |f| {
            let _ = render_tx.try_send((f.buffer.width(), f.buffer.height()));
        },
    )?;

    assert!(!a.screen.enabled());
    a.mute(true);
    assert!(!a.microphone.enabled());
    a.mute(false);
    assert!(a.microphone.enabled());

    a.offer().await?;
    let mut tick = interval(Duration::from_millis(10));
    while a.state() != "connected" || b.state() != "connected" {
        tokio::select! {
            Some(msg) = guest.rx.recv() => b.signal(msg).await?,
            Some(msg) = host.rx.recv() => a.signal(msg).await?,
            _ = tick.tick() => {}
        }
    }

    a.sharing(true);
    // Eight initialized frames with a moving stripe, reused without mutation.
    let frames: Vec<_> = (0..8)
        .map(|phase| {
            let mut buffer = I420Buffer::new_black(width, height);
            let y = buffer.data_mut().0;
            let size = y.len() / 8;
            y[phase * size..(phase + 1) * size].fill(200);
            VideoFrame::new(VideoRotation::VideoRotation0, buffer)
        })
        .collect();
    let mut tone = AudioFrame::new(48000, 1, 480);
    for (i, sample) in tone.data.to_mut().iter_mut().enumerate() {
        *sample = if (i / 24) % 2 == 0 { 2048 } else { -2048 };
    }
    let mut audio_clock = interval(Duration::from_millis(10));
    let mut video_clock = interval(Duration::from_secs_f64(1.0 / 60.0));
    video_clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut frame_index = 0;
    let mut audio_frames = 0;
    let _ = a.stats().await?;
    let _ = b.stats().await?;
    while audio_frames < seconds * 100 {
        tokio::select! {
            _ = audio_clock.tick() => {
                a_source.capture_frame(&tone).await?;
                b_source.capture_frame(&tone).await?;
                audio_frames+=1;
            }
            _ = video_clock.tick() => {
                a.source.capture_frame(&frames[frame_index%frames.len()]);
                frame_index+=1;
            }
        }
    }

    assert_eq!(render_rx.recv().await, Some((width, height)));
    let sent = a.stats().await?;
    let received = b.stats().await?;
    println!("{ptime} ms: {sent} / {received}");
    for report in [&sent, &received] {
        // This is the exact metrics object stored by the local trial exporter.
        let exported = report.to_string();
        assert!(!exported.contains(&lan_ip.to_string()));
        assert!(!exported.contains("candidate:"));
        assert!(!exported.contains("fingerprint"));
        assert_eq!(report["audioIn"]["codec"], "audio/opus");
        let packets = report["audioIn"]["packets"].as_u64().unwrap();
        let samples = report["audioIn"]["samples"].as_u64().unwrap();
        let expected = 48 * u64::from(ptime);
        assert!(packets > 10);
        assert!((samples / packets).abs_diff(expected) < expected / 4);
    }
    assert!(received["videoIn"]["decoded"].as_u64().unwrap() > 0);
    a.sharing(false);
    Ok(())
}
