# Windows GPU video in the protocol 3 room

Keep the room, discovery after LAN approval, per-viewer profiles, control
messages, local preview and player from v0.2.0. The earlier two-peer LAN v2
experiment is separate. This change uses no new network message. Retain the
macOS picker and existing Apple WebRTC factories.

Windows captures once with WGC and holds up to four owned D3D11 textures.
The capture worker updates only the latest local preview. Each viewer has
a separately paced NVENC session with its own rate and keyframe feedback.
Use the D3D11 video processor to fit the selected rectangle and convert to
SDR NV12 before encoding. The WebRTC source accepts compressed frames.
NVDEC maps decoded pixels to CUDA-registered D3D11 planes. A shader
converts them to BGRA. A lease holds the texture through Present. Keep UI
hit testing on the webview and all pixel data in native code.

Windows offers AV1, H.264 and HEVC. VP9 stays unavailable on this path
because NVENC cannot encode it. Keep HEVC manual as in protocol 3.
Probe AV1 on the chosen adapter for each new share. Driver requirements
include the Video Codec SDK 13.0 ABI. Per-viewer sessions consume GPU
resources and the encoder session limit depends on the driver and card.

Room state gates video on the active share and, for receive, on the
presenter's negotiated video SSRC. A hardware failure disables video and
asks for a local decision. Approval for sending limits this share to
H.264 up to 1080p30 across viewers. Approval for receiving requests that
profile through the existing preferences exchange. Only a matching low
profile permits software decode. Stop or a change of presenter discards
the decision. Losing the capture source stops sharing. The audio device
and room stay independent of these decisions.

## Verification

Run the repository checks, then use an x64 Visual Studio developer shell
for these optional synthetic Windows probes.

```bat
cargo test --release -p talkin-rtc probe_1440p -- --ignored --nocapture --test-threads=1
cl /nologo /std:c++20 /EHsc /MT /O2 /permissive- native/windows/window_probe.cpp native/windows/decoder.cpp /Fotarget\ /Fetarget\window-probe.exe /link d3d11.lib dxgi.lib d3dcompiler.lib windowsapp.lib user32.lib gdi32.lib mfplat.lib mfuuid.lib ole32.lib wtsapi32.lib comctl32.lib winmm.lib oleaut32.lib uuid.lib iphlpapi.lib advapi32.lib
target\window-probe.exe
```

The window probe captures only its own pattern. It exercises native
preview and two simultaneous output sizes. The WebRTC probe measures
synthetic codec transport separately. WebRTC encoder times exclude work
before submission. Neither probe establishes physical screen cadence.
Keep logs local. Before declaring 1440p120 accepted, measure distinct
presentations for 120 seconds after 30 seconds of warmup, with at least
99% delivered and at most 3% mean game FPS loss against voice only.
Check audio continuity, locked and disconnected displays, rapid switches,
late viewers, and both directions with Apple Silicon. Keep 165 fps disabled.
