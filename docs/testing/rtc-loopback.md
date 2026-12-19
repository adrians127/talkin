# Native media loopback

The current Rust tests exchange SDP and trickle ICE via the production
versioned TCP framing and address filters on loopback. A test-only adapter
uses the first eligible private interface as the allowed media address. Both libwebrtc peers
run in one process, using local UDP sockets and synthetic media. They require
a usable local IPv4 address and permission to bind sockets. No system devices
or capture permissions are used.

```sh
cargo test -p talkin-rtc native_media_loopback -- --nocapture
cargo test -p talkin-rtc probe_1440p60 -- --ignored --nocapture
```

The first test checks mute, both 10 and 20 ms packetization, and delivery of a
decoded 320×180 frame. The second runs a five-second moving stripe at a target
of 60 fps. Inspect both peers' reports. A passing test requires media delivery.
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

## Boundaries

These probes bypass audio devices, desktop capture and native display.
Windows interoperability, hardware decode, gameplay, full-app CPU/GPU utilization,
physical audio latency, screen-to-display latency and sustained rates remain
unverified. The binding's device audio track enables echo cancellation, gain
control and noise suppression together. The 10/20 ms choice requests the
opposite peer's packetization, so select the same value at both ends.
The network layer filters signaled ICE endpoints. The binding still gathers
local candidates across interfaces, and provides no strict interface binding.
