use super::*;
use libwebrtc::audio_source::native::NativeAudioSource;
use tokio::time::{interval, timeout, Duration};

#[tokio::test]
async fn native_media_loopback() -> Result<()> {
    for ptime in [10, 20] {
        timeout(
            Duration::from_secs(8),
            loopback(ptime, 320, 180, 1, 60, VideoCodec::Auto),
        )
        .await??;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "On-demand synthetic performance probe"]
async fn probe_1440p60() -> Result<()> {
    timeout(
        Duration::from_secs(20),
        loopback(10, 2560, 1440, 5, 60, VideoCodec::Auto),
    )
    .await?
}

#[tokio::test]
#[ignore = "On-demand per-codec performance probe"]
async fn probe_1440p120() -> Result<()> {
    for codec in VideoCodec::ALL {
        timeout(
            Duration::from_secs(30),
            loopback(10, 2560, 1440, 5, 120, codec),
        )
        .await??;
    }
    Ok(())
}

async fn loopback(
    ptime: u16,
    width: u32,
    height: u32,
    seconds: u64,
    fps: u16,
    codec: VideoCodec,
) -> Result<()> {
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

    a.transmit(false)?;
    b.transmit(false)?;
    a.offer().await?;
    let mut tick = interval(Duration::from_millis(10));
    while a.state() != "connected" || b.state() != "connected" {
        tokio::select! {
            Some(msg) = guest.rx.recv() => b.signal(msg).await?,
            Some(msg) = host.rx.recv() => a.signal(msg).await?,
            _ = tick.tick() => {}
        }
    }

    for peer in [&a, &b] {
        peer.verified_stats(lan_ip, lan_ip).await?;
        peer.transmit(true)?;
    }
    let selected = a.negotiated().context("missing negotiated video")?;
    assert_eq!(b.negotiated(), Some(selected));
    let requested = if codec == VideoCodec::Auto && ptime == 20 {
        a.available()
            .into_iter()
            .find(|c| *c != selected)
            .unwrap_or(selected)
    } else if codec == VideoCodec::Auto {
        selected
    } else {
        codec
    };
    if !a.available().contains(&requested) {
        println!("{requested:?} unavailable");
        return Ok(());
    }
    let switch_at = if ptime == 20 { 30 } else { 0 };
    a.quality(
        VideoProfile {
            height: 1440,
            fps,
            codec: requested,
        },
        true,
    )?;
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
    let mut video_clock = interval(Duration::from_secs_f64(1.0 / f64::from(fps)));
    video_clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut frame_index = 0;
    let mut audio_frames = 0;
    let _ = a.stats().await?;
    let _ = b.stats().await?;
    while audio_frames < seconds * 100 {
        if requested != selected && audio_frames == switch_at && a.negotiated() != Some(requested) {
            a.prefer(requested)?;
            a.offer().await?;
            loop {
                tokio::select! {
                    Some(msg)=guest.rx.recv()=>b.signal(msg).await?,
                    Some(msg)=host.rx.recv()=>{
                        let answer=matches!(msg,Signal::Answer(_));
                        a.signal(msg).await?;
                        if answer{break}
                    }
                }
            }
            assert_eq!(a.negotiated(), Some(requested));
        }
        tokio::select! {
            _ = audio_clock.tick() => {
                a_source.capture_frame(&tone).await?;
                b_source.capture_frame(&tone).await?;
                audio_frames+=1;
            }
            _ = video_clock.tick() => {
                a.source().capture_frame(&frames[frame_index%frames.len()]);
                frame_index+=1;
            }
        }
    }

    assert_eq!(render_rx.recv().await, Some((width, height)));
    let sent = a.verified_stats(lan_ip, lan_ip).await?;
    let received = b.verified_stats(lan_ip, lan_ip).await?;
    println!(
        "{requested:?} at {fps} fps, {frame_index} input frames, {ptime} ms: {sent} / {received}"
    );
    assert_eq!(
        received["videoIn"]["codec"]
            .as_str()
            .and_then(VideoCodec::from_mime),
        Some(requested)
    );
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

// Share one track and one video source per synthetic participant. Add the
// seventh peer after sharing begins and drop the first peer independently.
#[tokio::test]
#[ignore = "On-demand full mesh of 21 synthetic native connections"]
async fn seven_way_mesh() -> Result<()> {
    timeout(Duration::from_secs(60), mesh()).await?
}

async fn mesh() -> Result<()> {
    let lan = talkin_network::interfaces()?
        .into_iter()
        .next()
        .context("LAN required")?;
    let ip = lan.ip;
    let mut nodes = Vec::new();
    let mut links = Vec::new();
    let mut tone = AudioFrame::new(48000, 1, 480);
    for (i, sample) in tone.data.to_mut().iter_mut().enumerate() {
        *sample = if i % 48 < 24 { 3000 } else { -3000 };
    }
    let frame = VideoFrame::new(
        VideoRotation::VideoRotation0,
        I420Buffer::new_black(320, 180),
    );
    for next in 0..7 {
        let factory = PeerConnectionFactory::with_zero_playout_delay();
        let source = NativeAudioSource::new(AudioSourceOptions::default(), 48000, 1, 20);
        let track = factory.create_audio_track("microphone", source.clone());
        nodes.push((factory, source, track, video_source()));
        for i in 0..next {
            let (mut left, mut right) = talkin_network::test_pair(lan.clone()).await?;
            let build = |idx: usize, tx| {
                let (factory, _, track, screen) = &nodes[idx];
                Peer::build(factory, track.clone(), screen.clone(), tx, 10, drop)
            };
            let a = build(i, left.tx.clone())?;
            let b = build(next, right.tx.clone())?;
            a.transmit(false)?;
            b.transmit(false)?;
            a.offer().await?;
            let mut tick = interval(Duration::from_millis(10));
            while a.state() != "connected" || b.state() != "connected" {
                tokio::select! {
                    Some(m)=left.rx.recv()=>a.signal(m).await?,
                    Some(m)=right.rx.recv()=>b.signal(m).await?,
                    _=tick.tick()=>{}
                }
            }
            for peer in [&a, &b] {
                peer.verified_stats(ip, ip).await?;
                peer.transmit(true)?;
            }
            a.sharing(i == 0);
            links.push((i, a, b, left, right));
        }
        if next < 5 {
            continue;
        }
        let mut tick = interval(Duration::from_millis(10));
        for n in 0..100 {
            tick.tick().await;
            for (_, source, _, _) in &nodes {
                source.capture_frame(&tone).await?;
            }
            if n % 4 == 0 {
                nodes[0].3.capture_frame(&frame);
            }
        }
        for (i, a, b, _, _) in &links {
            for peer in [a, b] {
                let report = peer.verified_stats(ip, ip).await?;
                ensure!(
                    report["audioIn"]["packets"].as_u64().unwrap_or_default() > 10,
                    "Missing audio"
                );
            }
            if *i == 0 {
                ensure!(
                    b.stats().await?["videoIn"]["decoded"]
                        .as_u64()
                        .unwrap_or_default()
                        > 0,
                    "Missing presentation"
                );
            }
        }
    }
    assert_eq!(links.len(), 21);
    links.retain(|(i, ..)| *i != 0);
    assert_eq!(links.len(), 15);
    for (_, a, b, _, _) in links {
        assert_eq!(a.state(), "connected");
        assert_eq!(b.state(), "connected");
    }
    Ok(())
}
