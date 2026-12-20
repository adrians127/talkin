use super::*;
use libwebrtc::video_frame::native::VideoFrameBufferExt;
use std::sync::{
    atomic::{AtomicU16, Ordering},
    Arc, Mutex, Weak,
};

pub(super) struct Sink {
    pub source: NativeVideoSource,
    pub height: AtomicU16,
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
