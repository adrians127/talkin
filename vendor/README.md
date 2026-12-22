Talkin pins the Windows and macOS sources of LiveKit rust-sdks
7c1db582186a030c9a766fa8b9fb3d05fd403124 (libwebrtc 0.5.1 and webrtc-sys
0.4.1 from crates.io, Apache-2.0). Linux accelerator subdirectories, tests
and workspace tooling are omitted. Talkin modifies sender codec selection,
factory policy and native texture access. See docs/adr/gpu-video.md.

ffnvcodec headers come from FFmpeg/nv-codec-headers n13.0.19.0
(e844e5b26f46bb77479f063029595293aa8f812d). Each header includes its
permission notice. No NVIDIA binaries or SDK samples are redistributed.
