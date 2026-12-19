# Native media loopback

The Rust tests exchange SDP and trickle ICE in memory. Both libwebrtc peers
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

## Boundaries

These probes bypass TCP, audio devices, desktop capture and native display.
Windows interoperability, hardware decode, gameplay, CPU/GPU utilization,
physical audio latency, screen-to-display latency and sustained rates remain
unverified. The binding's device audio track enables echo cancellation, gain
control and noise suppression together. The 10/20 ms choice requests the
opposite peer's packetization, so select the same value at both ends.
The network layer filters signaled ICE endpoints. The binding still gathers
local candidates across interfaces, and provides no strict interface binding.
