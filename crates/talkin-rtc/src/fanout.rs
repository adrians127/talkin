use super::*;
use libwebrtc::video_frame::native::VideoFrameBufferExt;
use std::sync::{
    atomic::{AtomicU16, Ordering},
    Arc, Mutex, Weak,
};

pub(super) struct Sink {
    pub source: NativeVideoSource,
    pub height: AtomicU16,
    #[cfg(windows)]
    pub view: Mutex<Option<View>>,
}

#[derive(Default, Clone)]
pub struct Fanout(Arc<Mutex<Vec<Weak<Sink>>>>);
impl Fanout {
    pub(super) fn attach(&self, sink: &Arc<Sink>) {
        let mut list = self.0.lock().unwrap();
        list.retain(|s| s.strong_count() > 0);
        list.push(Arc::downgrade(sink));
    }
    // Never hold the registration lock during conversion or WebRTC callbacks.
    pub fn capture_frame<T: AsRef<dyn VideoBuffer> + VideoBuffer>(&self, frame: &VideoFrame<T>) {
        let sinks: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        let buffer = frame.buffer.as_ref();
        let mut scaled = std::collections::BTreeMap::new();
        for sink in sinks {
            let height = sink.height.load(Ordering::Acquire);
            if height == 0 {
                continue;
            }
            if let Some((w, h)) = fit(buffer.width(), buffer.height(), height) {
                let small = scaled.entry(height).or_insert_with(|| {
                    VideoFrame::new(
                        frame.rotation,
                        VideoFrameBufferExt::to_i420(&frame.buffer).scale(w, h),
                    )
                });
                sink.source.capture_frame(small);
            } else {
                sink.source.capture_frame(frame);
            }
        }
    }
}
fn fit(w: u32, h: u32, height: u16) -> Option<(i32, i32)> {
    let ratio = (height as f64 / h as f64).min(height as f64 * 16. / 9. / w as f64);
    (ratio < 1.).then(|| {
        (
            ((w as f64 * ratio) as i32 & !1).max(2),
            ((h as f64 * ratio) as i32 & !1).max(2),
        )
    })
}
#[test]
fn bounds_without_upscaling() {
    assert_eq!(fit(1920, 1080, 1440), None);
    assert_eq!(fit(2560, 1440, 1080), Some((1920, 1080)));
    assert_eq!(fit(2560, 1080, 720), Some((1280, 540)));
}

#[cfg(windows)]
pub(super) struct View {
    id: u64,
    profile: VideoProfile,
    next: std::time::Instant,
}
#[cfg(windows)]
impl Sink {
    pub fn configure(&self, profile: Option<VideoProfile>) {
        static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut view = self.view.lock().unwrap();
        if view.as_ref().map(|v| v.profile) != profile {
            *view = profile.map(|profile| View {
                id: ID.fetch_add(1, Ordering::Relaxed),
                profile,
                next: std::time::Instant::now(),
            });
        }
    }
}

#[cfg(windows)]
impl Fanout {
    // The WGC thread owns the encoders. Skip early frames before doing GPU work.
    pub fn for_each_view(
        &self,
        mut visit: impl FnMut(u64, VideoProfile, bool, &NativeVideoSource),
    ) {
        let sinks: Vec<_> = self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        let now = std::time::Instant::now();
        for sink in sinks {
            let (id, profile, submit) = {
                let mut lock = sink.view.lock().unwrap();
                let Some(view) = lock.as_mut() else { continue };
                let period =
                    std::time::Duration::from_secs_f64(1. / f64::from(view.profile.fps.max(1)));
                let submit = now + period / 4 >= view.next;
                if submit {
                    view.next = (view.next + period).max(now);
                }
                (view.id, view.profile, submit)
            };
            visit(id, profile, submit, &sink.source);
        }
    }
}
