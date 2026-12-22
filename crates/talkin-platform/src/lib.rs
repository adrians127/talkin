//! Native capture is thread-affine. Only owned frames cross into the UI thread.
use anyhow::{ensure, Result};
use libwebrtc::video_frame::{
    BoxVideoFrame, VideoBuffer, VideoFormatType, VideoFrame, VideoRotation,
};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, Mutex,
};
use std::{ffi::c_void, ptr, thread, time::Duration};
use tokio::sync::oneshot;

extern "C" {
    fn tk_microphone() -> bool;
    fn tk_codecs() -> u32;
    fn tk_displays(ids: *mut u64, cap: u32) -> u32;
    #[cfg(target_os = "macos")]
    fn tk_screen_access() -> bool;
    #[cfg(target_os = "macos")]
    fn tk_start(
        id: u64,
        stopped: extern "C" fn(*mut c_void) -> bool,
        context: *mut c_void,
        cancelled: *mut bool,
    ) -> *mut c_void;
    #[cfg(windows)]
    fn tk_start(
        id: u64,
        mode: u32,
        fps: u32,
        context: *mut c_void,
        stop: extern "C" fn(*mut c_void) -> bool,
    ) -> *mut c_void;
    #[cfg(windows)]
    fn tk_picture(handle: *const c_void) -> *mut c_void;
    #[cfg(windows)]
    fn tk_render_picture(handle: *mut c_void, w: u32, h: u32);
    #[cfg(windows)]
    fn tk_preview(handle: *mut c_void) -> *mut c_void;
    #[cfg(windows)]
    fn tk_encode_view(
        handle: *mut c_void,
        id: u64,
        codec: u32,
        height: u32,
        fps: u32,
        submit: bool,
        key: bool,
        rate: u32,
        data: *mut *const u8,
        size: *mut u32,
        w: *mut u32,
        h: *mut u32,
    ) -> i32;
    fn tk_stop(handle: *mut c_void);
    #[cfg(target_os = "macos")]
    fn tk_poll(handle: *mut c_void, image: *mut *mut c_void) -> i32;
    #[cfg(windows)]
    fn tk_poll(
        handle: *mut c_void,
        image: *mut *const u8,
        width: *mut u32,
        height: *mut u32,
        stride: *mut u32,
        cpu: bool,
    ) -> i32;
    fn tk_viewport(window: *mut c_void, x: f64, y: f64, w: f64, h: f64);
    fn tk_render(cv: *mut c_void, bgra: *const u8, w: u32, h: u32);
}

pub fn microphone() -> bool {
    // SAFETY: blocking permission check without borrowed arguments.
    unsafe { tk_microphone() }
}

pub fn capabilities() -> Vec<String> {
    // SAFETY: native probe owns its sessions and returns a bit mask.
    let bits = unsafe { tk_codecs() };
    ["H.264", "VP9", "AV1"]
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let has = |bit: u32| {
                if bits & (bit << (2 * i)) != 0 {
                    "yes"
                } else {
                    "no"
                }
            };
            format!(
                "{name} hardware advertised: encode {}, decode {}",
                has(1),
                has(2)
            )
        })
        .collect()
}

extern "C" fn stopped(context: *mut c_void) -> bool {
    // SAFETY: tk_start calls only on the owning worker, before returning.
    let cancel = unsafe { &mut *context.cast::<oneshot::Receiver<()>>() };
    !matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty))
}

#[cfg(target_os = "macos")]
#[test]
fn closing_the_session_cancels_the_native_picker() {
    let (stop, mut receiver) = oneshot::channel::<()>();
    let context = ptr::from_mut(&mut receiver).cast();
    assert!(!stopped(context));
    drop(stop);
    assert!(stopped(context));
}

#[cfg(target_os = "macos")]
fn display_choices(granted: bool, physical: impl FnOnce() -> Vec<u64>) -> Vec<u64> {
    if granted {
        physical()
    } else {
        vec![0]
    } // A single virtual choice opens the system picker.
}
#[cfg(target_os = "macos")]
#[test]
fn stale_grant_uses_picker_instead_of_direct_display_ids() {
    assert_eq!(
        display_choices(false, || panic!("must not enumerate")),
        vec![0]
    );
    assert_eq!(display_choices(true, || vec![3, 4]), vec![3, 4]);
}

pub fn displays() -> Vec<u64> {
    #[cfg(target_os = "macos")]
    // SAFETY: preflight only queries the current process grant.
    return display_choices(unsafe { tk_screen_access() }, physical_displays);
    #[cfg(windows)]
    physical_displays()
}

fn physical_displays() -> Vec<u64> {
    let mut ids = [0; 32];
    // SAFETY: both implementations bound their writes to cap and retain no pointer.
    let n = unsafe { tk_displays(ids.as_mut_ptr(), ids.len() as u32) };
    ids[..n as usize].to_vec()
}

struct Stream(*mut c_void);
impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: created successfully on this worker and released exactly once.
        unsafe { tk_stop(self.0) }
    }
}

// Per-capture slot. The room can sample at a lower rate without backpressure
// or letting a stopped worker publish frames to the next presenter.
#[derive(Clone, Default)]
struct Preview(Arc<Mutex<Option<BoxVideoFrame>>>);

impl Preview {
    fn publish<T: VideoBuffer + AsRef<dyn VideoBuffer> + 'static>(
        &self,
        source: &talkin_rtc::Fanout,
        buffer: T,
    ) {
        let frame = VideoFrame::new(VideoRotation::VideoRotation0, buffer);
        source.capture_frame(&frame);
        let owned: BoxVideoFrame = VideoFrame::new(frame.rotation, Box::new(frame.buffer));
        *self.0.lock().unwrap() = Some(owned);
    }

    fn take(&self) -> Option<BoxVideoFrame> {
        self.0.lock().unwrap().take()
    }
}

#[test]
fn preview_keeps_only_the_latest_frame_without_viewers() {
    use libwebrtc::video_frame::I420Buffer;
    let source = talkin_rtc::Fanout::default();
    let preview = Preview::default();
    let worker = preview.clone();
    worker.publish(&source, I420Buffer::new(16, 16));
    worker.publish(&source, I420Buffer::new(32, 16));
    assert_eq!(preview.take().unwrap().buffer.width(), 32);
    assert!(preview.take().is_none());
}

impl Stream {
    #[cfg(target_os = "macos")]
    fn poll(
        &self,
        source: &talkin_rtc::Fanout,
        preview: &Preview,
        _mode: &AtomicU8,
    ) -> Result<bool> {
        let mut cv = ptr::null_mut();
        // SAFETY: tk_poll transfers a retained CVPixelBuffer on success.
        let result = unsafe { tk_poll(self.0, &mut cv) };
        ensure!(result >= 0, "Display capture was interrupted");
        if result == 0 {
            return Ok(false);
        }
        // SAFETY: webrtc-sys 0.4.1 consumes the transferred +1 reference.
        let image =
            unsafe { libwebrtc::video_frame::native::NativeBuffer::from_cv_pixel_buffer(cv) };
        preview.publish(source, image);
        Ok(true)
    }

    #[cfg(windows)]
    fn poll(
        &self,
        source: &talkin_rtc::Fanout,
        preview: &Preview,
        mode: &AtomicU8,
    ) -> Result<bool> {
        use libwebrtc::{native::yuv_helper::argb_to_i420, video_frame::I420Buffer};
        let (mut data, mut w, mut h, mut pitch) = (ptr::null(), 0, 0, 0);
        let cpu = mode.load(Ordering::Acquire) == CPU;
        // SAFETY: valid out parameters, handle remains owned by this thread.
        let result = unsafe { tk_poll(self.0, &mut data, &mut w, &mut h, &mut pitch, cpu) };
        ensure!(result >= 0, "Display capture was interrupted");
        if result == 0 {
            return Ok(false);
        }
        if !cpu {
            use libwebrtc::video_frame::{
                native::NativeBuffer, EncodedFrameType, EncodedVideoCodec, EncodedVideoFrame,
            };
            // SAFETY: tk_preview transfers one owned texture lease. Wrapping it never maps the pixels.
            let p = unsafe { tk_preview(self.0) };
            ensure!(!p.is_null(), "Cannot retain preview");
            let image = unsafe { NativeBuffer::from_d3d_picture(p) };
            let frame: BoxVideoFrame =
                VideoFrame::new(VideoRotation::VideoRotation0, Box::new(image));
            *preview.0.lock().unwrap() = Some(frame);
            if mode.load(Ordering::Acquire) != GPU {
                return Ok(true);
            }
            source.for_each_view(|id, profile, submit, sink| {
                let (codec, format) = match profile.codec {
                    talkin_rtc::VideoCodec::Av1 => (4, EncodedVideoCodec::AV1),
                    talkin_rtc::VideoCodec::H265 => (2, EncodedVideoCodec::H265),
                    talkin_rtc::VideoCodec::H264 => (1, EncodedVideoCodec::H264),
                    _ => {
                        mode.store(FAILED, Ordering::Release);
                        return;
                    }
                };
                let (mut payload, mut size, mut width, mut height) = (ptr::null(), 0, 0, 0);
                let key = submit && (sink.take_keyframe_request() || result == 3);
                let rate = if submit {
                    sink.take_rate_control_request()
                        .map_or(0, |r| r.target_bitrate_bps as u32)
                } else {
                    0
                };
                // SAFETY: all native resources are thread-affine. Copy the
                // compressed access unit before invoking the next viewer.
                let r = unsafe {
                    tk_encode_view(
                        self.0,
                        id,
                        codec,
                        profile.height.into(),
                        profile.fps.into(),
                        submit,
                        key,
                        rate,
                        &mut payload,
                        &mut size,
                        &mut width,
                        &mut height,
                    )
                };
                if !submit {
                    return;
                }
                if r <= 0 || size == 0 || size > 16 * 1024 * 1024 || payload.is_null() {
                    let _ = mode.compare_exchange(GPU, FAILED, Ordering::AcqRel, Ordering::Acquire);
                    return;
                }
                // SAFETY: the encoder holds size initialized bytes until reuse.
                let payload = unsafe { std::slice::from_raw_parts(payload, size as usize) };
                sink.capture_encoded_frame(&EncodedVideoFrame {
                    codec: format,
                    payload,
                    timestamp_us: 0,
                    frame_type: if r == 2 {
                        EncodedFrameType::Key
                    } else {
                        EncodedFrameType::Delta
                    },
                    resolution: libwebrtc::video_source::VideoResolution { width, height },
                    frame_metadata: None,
                });
            });
            return Ok(true);
        }
        ensure!(
            w > 0 && h > 0 && w <= 16384 && h <= 16384 && pitch >= 4 * w && pitch <= 131072,
            "Invalid texture"
        );
        // SAFETY: the staging texture stays mapped until the next poll or stop.
        let pixels = unsafe { std::slice::from_raw_parts(data, (pitch * h) as usize) };
        let mut buffer = I420Buffer::new(w, h);
        let (sy, su, sv) = buffer.strides();
        let (y, u, v) = buffer.data_mut();
        argb_to_i420(pixels, pitch, y, sy, u, su, v, sv, w as i32, h as i32);
        if w > 1920 || h > 1080 || (w | h) & 1 != 0 {
            let ratio = 1.0_f64.min(1920. / w as f64).min(1080. / h as f64);
            buffer = buffer.scale(
                (w as f64 * ratio) as i32 & !1,
                (h as f64 * ratio) as i32 & !1,
            );
        }
        preview.publish(source, buffer);
        Ok(true)
    }
}

const GPU: u8 = 0;
const FAILED: u8 = 1;
const CPU: u8 = 2;

/// Dropping this sender also cancels a start in progress.
pub struct Capture {
    pub av1: bool,
    mode: Arc<AtomicU8>,
    preview: Preview,
    _stop: oneshot::Sender<()>,
}
impl Capture {
    pub fn failed(&self) -> bool {
        self.mode.load(Ordering::Acquire) == FAILED
    }
    pub fn allow_cpu(&self) {
        self.mode.store(CPU, Ordering::Release);
    }
    pub fn take_preview(&self) -> Option<BoxVideoFrame> {
        self.preview.take()
    }

    pub fn running(&self) -> bool {
        !self._stop.is_closed()
    }
    pub async fn start(id: u64, source: talkin_rtc::Fanout) -> Result<Option<Self>> {
        ensure!(
            (cfg!(target_os = "macos") && id == 0) || physical_displays().contains(&id),
            "Display is no longer available"
        );
        let epoch = generation();
        let mode = Arc::new(AtomicU8::new(GPU));
        let backend = mode.clone();
        let preview = Preview::default();
        let output = preview.clone();
        let (stop, mut cancel) = oneshot::channel();
        let (ready, wait) = oneshot::channel();
        thread::Builder::new()
            .name("screen-capture".into())
            .spawn(move || {
                #[cfg(target_os = "macos")]
                let handle = {
                    let mut cancelled = false;
                    // SAFETY: pointers remain valid for the synchronous call. The native
                    // picker never captures them in an escaping callback.
                    let handle = unsafe {
                        tk_start(
                            id,
                            stopped,
                            ptr::from_mut(&mut cancel).cast(),
                            &mut cancelled,
                        )
                    };
                    if cancelled {
                        let _ = ready.send(None);
                        return;
                    }
                    handle
                };
                #[cfg(windows)]
                let av1 = {
                    extern "C" {
                        fn tk_gpu_probe(codec: u32, monitor: u64) -> u32;
                    }
                    // SAFETY: generates synthetic frames on the selected adapter without reading the monitor.
                    unsafe { tk_gpu_probe(4, id) & 1 != 0 }
                };
                #[cfg(not(windows))]
                let av1 = true;
                #[cfg(windows)]
                // SAFETY: the display ID was validated and the handle stays on this worker.
                let handle =
                    unsafe { tk_start(id, 0, 120, ptr::from_mut(&mut cancel).cast(), stopped) };
                if handle.is_null() {
                    return;
                }
                let stream = Stream(handle);
                if ready.send(Some(av1)).is_err() {
                    return;
                }
                let mut next = std::time::Instant::now();
                while epoch == generation()
                    && matches!(cancel.try_recv(), Err(oneshot::error::TryRecvError::Empty))
                {
                    let wait = match stream.poll(&source, &output, &backend) {
                        Err(_) => break,
                        Ok(true) => {
                            let fps = if backend.load(Ordering::Acquire) == CPU {
                                30.
                            } else {
                                120.
                            };
                            let now = std::time::Instant::now();
                            next = (next + Duration::from_secs_f64(1. / fps)).max(now);
                            next.saturating_duration_since(now)
                        }
                        Ok(false) => Duration::from_millis(1),
                    };
                    thread::sleep(wait);
                }
            })?;
        let Some(av1) = wait.await? else {
            return Ok(None);
        };
        Ok(Some(Self {
            av1,
            mode,
            _stop: stop,
            preview,
        }))
    }
}

/// # Safety
/// Caller must pass a live NSWindow or HWND on the single UI thread.
pub unsafe fn viewport(window: *mut c_void, rect: [f64; 4]) {
    unsafe { tk_viewport(window, rect[0], rect[1], rect[2], rect[3]) }
}

/// # Safety
/// Only call on the same UI thread as viewport.
pub unsafe fn render(frame: BoxVideoFrame) {
    let buffer = frame.buffer;
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return;
    }
    #[cfg(target_os = "macos")]
    if let Some(native) = buffer.as_native() {
        let cv = native.get_cv_pixel_buffer();
        if !cv.is_null() {
            // SAFETY: the frame keeps the pixel buffer alive for the call.
            unsafe { tk_render(cv, ptr::null(), w, h) }
            return;
        }
    }
    #[cfg(windows)]
    if buffer.as_native().is_some() {
        // SAFETY: frame owns the native picture until present returns.
        unsafe { tk_render_picture(tk_picture(buffer.native_handle()), w, h) };
        return;
    }
    let mut bgra = vec![0; (w * h * 4) as usize];
    buffer.to_argb(VideoFormatType::ARGB, &mut bgra, w * 4, w as i32, h as i32);
    // SAFETY: tk_render copies this BGRA slice into its own storage synchronously.
    unsafe { tk_render(ptr::null_mut(), bgra.as_ptr(), w, h) }
}

extern "C" {
    fn tk_network(index: u32, label: *mut u8, key: *mut u8, cap: usize) -> i32;
    fn tk_computer(label: *mut u8, cap: usize);
}
fn string(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
}

pub fn computer() -> String {
    let mut buf = [0; 512];
    // SAFETY: native code writes at most the supplied capacity during this call.
    unsafe { tk_computer(buf.as_mut_ptr(), buf.len()) }
    string(&buf)
}

pub fn network(index: u32) -> Option<(String, Option<String>, bool)> {
    let (mut name, mut key) = ([0; 512], [0; 512]);
    // SAFETY: both output buffers have cap bytes and remain valid through return.
    let kind = unsafe { tk_network(index, name.as_mut_ptr(), key.as_mut_ptr(), name.len()) };
    let key = string(&key);
    (kind > 0).then(|| (string(&name), (!key.is_empty()).then_some(key), kind == 2))
}

extern "C" {
    fn tk_watch(handle: *mut c_void) -> bool;
    fn tk_generation() -> u32;
    fn tk_unwatch();
    fn tk_suspended() -> bool;
    fn tk_chime(joined: bool);
    fn tk_language() -> u32;
}
/// # Safety
/// Install once on the UI thread with the live main window handle.
pub unsafe fn watch(handle: *mut c_void) -> bool {
    unsafe { tk_watch(handle) }
}
pub fn suspended() -> bool {
    // SAFETY: reads and acknowledges a process-wide atomic event flag.
    unsafe { tk_suspended() }
}
pub fn chime(joined: bool) {
    // SAFETY: OS playback uses static names and retains no caller memory.
    unsafe { tk_chime(joined) }
}
pub fn language() -> u32 {
    // SAFETY: OS lookup returns a numeric code and retains no caller memory.
    unsafe { tk_language() }
}

pub fn generation() -> u32 {
    // SAFETY: reads only the process-wide atomic counter.
    unsafe { tk_generation() }
}
/// # Safety
/// Call once on the main thread at exit after installing watch.
pub unsafe fn unwatch() {
    unsafe { tk_unwatch() }
}

// A single retained wake-up handles bursts without queuing unbounded callbacks.
// OS observers own no references to the async runtime or a window.
static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();
#[no_mangle]
extern "C" fn tk_changed() {
    CHANGED.notify_one();
}
pub async fn changed() {
    CHANGED.notified().await
}
