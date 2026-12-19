# Native two-peer media trial

Historical prototype decision. See [Automatic LAN room](automatic-room.md) for the current design.

## Scope

The approved sequence requires a Windows to Mac media trial before discovery and the production UI. This branch implements manual host and join with one peer and explicit consent per attempt. It keeps Tauri in the composition root. The Rust session owns the call task, a bounded command queue and a watch snapshot. React polls metadata twice per second. It sends display identifiers and the measured video rectangle through IPC. Rust generates the frontend response types with ts-rs.

## Provisional binding choice

Use LiveKit libwebrtc 0.5.1 and webrtc-sys 0.4.1 for reproducibility during the trial. Review the pin after the Windows measurements. No LiveKit service is involved. Platform audio devices are acquired through the default audio device module and released on teardown. The binding enables noise suppression, gain control and echo cancellation together. The SDP requests mono Opus at 48 kHz, up to 64 kb/s, using the requested packet duration. Set the same request at each end.

Negotiate the video track alongside audio and enable it for sharing. The test prefers H.264 because the M1 actually used VideoToolbox while AV1 used software despite being advertised by the hardware backend. VP9 and AV1 are candidates when available. Hardware preference cannot guarantee a hardware path. Use the actual WebRTC implementation and counters in each run. Media Foundation and VideoToolbox probes report OS capabilities separately.

## Ownership and cost

A worker owns each capture handle. On macOS ScreenCaptureKit supplies a retained NV12 CVPixelBuffer through a single latest-frame slot. The pinned bridge consumes its reference. On receive, Core Image draws to a Metal layer. On Windows the prototype uses Windows Graphics Capture, a two-frame pool, D3D11 staging readback, BGRA to I420 conversion and a D3D11 swap chain. Windows readback and software conversion are known costs. A direct Media Foundation encoder integration depends on the hardware trial. The native renderer fits the source inside the webview's reserved rectangle. A single pending draw replaces stale frames.

The target is at most 2560×1440 at 60 fps with aspect ratio preserved. A 16:10 screen can produce 2304×1440. Use a 16:9 external display for a comparable trial. WebRTC handles rate control. The four application quality profiles and per-peer adaptation are future work.

The first active share owns the stage. For simultaneous active shares the lower IPv4 address wins until client identifiers are introduced. A received share cancels a pending local request. Leaving, signaling loss, detected interface changes and capture failure end the corresponding stream. Network changes that preserve interface name, IP and prefix can go undetected. See the [LAN decision](manual-lan-signaling.md).
