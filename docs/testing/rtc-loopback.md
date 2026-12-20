# Native media loopback

The current Rust tests exchange SDP and trickle ICE via the production
versioned TCP framing and address filters on loopback. A test-only adapter
uses the first eligible private interface as the allowed media address. Both libwebrtc peers
run in one process, using local UDP sockets and synthetic media. They require
a usable local IPv4 address and permission to bind sockets. No system devices
or capture permissions are used.

```sh
cargo test -p talkin-rtc native_media_loopback -- --nocapture
pnpm bench:video
```

The first test checks mute, both 10 and 20 ms packetization, and delivery of a
decoded 320×180 frame. The second runs a five-second moving stripe at a target
of 60 fps and then targets 120 fps for each available codec. Inspect both peers' reports. A passing test requires media delivery.
Always check resolutions, encoded and decoded counts, final fps, drops,
implementation names and power efficiency before drawing performance conclusions.
The synthetic source uses eight reusable frames and compresses unusually well.

## Observations on 2026-12-19

Apple M1, macOS, debug build, libwebrtc 0.5.1, webrtc-sys 0.4.1.
At 320×180, each direction received 99–100 Opus packets in about one second
with 10 ms requested and 49 packets with 20 ms requested.

| Five-second H.264 probe | Observation |
| --- | --- |
| Frame size at both ends | 2560×1440 |
| Final reported fps | 60 sent and 60 received |
| Video frames | 294 encoded, 293 decoded, 0 reported dropped |
| Mean encode time | 10.44 ms |
| RTP payload rate | 2.37 Mb/s video, 64.36 kb/s audio |
| Opus with 10 ms requested | 500 packets each way, 0 lost, 1 ms final jitter |
| Encoder and decoder | VideoToolbox for both, power-efficient flag true only for encoder |

With codec preference temporarily reordered in development, small 320×180
tests used libvpx for VP9 encode/decode and libaom/dav1d for AV1. The hardware
backend advertised AV1 despite the observed software implementation. The
prototype prefers H.264 and requests hardware encoding. Treat advertised
codec lists as hints. Verify the actual runtime implementation in each run.

## Integrated repeats

The initial observations above used in-memory signaling. After adding TCP,
the same 5-second M1 probe encoded 295 and decoded 294 frames (58.8 fps
averaged over the nominal source duration). The reported end rate was 60 fps,
the mean encode time 13.86 ms and the video payload rate 2.35 Mb/s.
Each end received 500 Opus packets with zero reported loss. The separate
VideoToolbox probe succeeded for H.264 hardware encode and decode only.

The table measures the debug test executable directly using macOS
`/usr/bin/time -lp`. CPU seconds include both peers in this process.
They exclude external services and driver activity. The final fps is a
short-window measurement. The synthetic source skips ticks under load.

| Run | Wall s | User + system s | Max RSS bytes | Encoded / decoded | Final fps | Mean encode ms |
| --- | --- | --- | --- | --- | --- | --- |
| Concurrent browser tests | 5.19 | 0.69 + 0.36 | 100745216 | 275 / 274 | 35 | 10.30 |
| Standalone repeat | 5.16 | 1.03 + 0.57 | 100548608 | 295 / 294 | 60 | 15.07 |

Both runs reported zero decoded-frame drops and zero audio packet loss.
The difference merits a longer trial under controlled load. These measurements
do not establish sustained 60 fps or prove the cause of the variation.

## Windows 11 x64 observations on 2026-12-19

Code revision `e28efb4` (original `e98f13f`) on Windows build 26300, AMD Ryzen 5 7500F, NVIDIA
GeForce RTX 5080 (driver 610.88), Rust 1.100.1, MSVC 14.44 and SDK 10.0.26100.0.
The debug workspace tests passed with both 10 and 20 ms Opus. The separate
`pnpm bench:video` probe used libwebrtc 0.5.1 and webrtc-sys 0.4.1.

| Five-second synthetic H.264 probe | Observation |
| --- | --- |
| Dimensions and final rates | 2560×1440, 60 fps sent and 60 received |
| Frames | 297 encoded, 296 decoded, 0 reported drops |
| Encoder and decoder | OpenH264 and FFmpeg, both power-efficient flags false |
| Mean encode time | 12.27 ms |
| Outbound RTP payload rates | 1.48 Mb/s video, 64.38 kb/s audio |
| Opus with 10 ms requested | 500 packets each way, 0 lost, 0 ms final jitter |

The sender averaged 59.4 encoded frames per second over the nominal duration.
OpenH264 logged frame-rate and screen-content parameter warnings. These results
cover a short, easily compressed synthetic input. Repeat with actual desktop
capture and independent timing before claiming sustained 60 fps.

Media Foundation listed hardware encoders for H.264 and AV1, no VP9 encoder
and no hardware decoders in this probe. WebRTC returned an empty hardware
encoder list and used software H.264. The pinned `webrtc-sys` build script
enables its NVIDIA backend under Linux only. Investigate a Windows encoder
bridge separately before claiming NVENC acceleration. VP9 and AV1 calls remain
untested here.

The Windows audio stimulus matched the supplied WAV byte for byte. The analyzer
found 30 pulses with a median and P95 of 60 ms in a synthetic stereo fixture
with a known 2,880-sample delay. Physical audio latency remains unmeasured.

## Apple Silicon retest after Windows integration

Revision `162b22d` (original `7b76213`) on the M1 passed the workspace checks, integration suite,
browser tests with mocked IPC, package signature check and the same 60 ms
synthetic stereo calibration. The five-second H.264 probe encoded 295 and
decoded 294 frames at 2560×1440 with VideoToolbox. The mean encoding time
was 15.06 ms, final reported rate 60 fps, and nominal decoded average 58.8 fps.
Both audio directions received 500 packets and reported zero loss. This test
used two peers on the Mac and did not connect to the Windows executable.

## Boundaries

These probes bypass audio devices, desktop capture and native display.
Windows interoperability, hardware decode, gameplay, full-app CPU/GPU utilization,
physical audio latency, screen-to-display latency and sustained rates remain
unverified. The binding's device audio track enables echo cancellation, gain
control and noise suppression together. The 10/20 ms choice requests the
opposite peer's packetization, so select the same value at both ends.
The network layer filters signaled ICE endpoints. The binding still gathers
local candidates across interfaces, and provides no strict interface binding.
