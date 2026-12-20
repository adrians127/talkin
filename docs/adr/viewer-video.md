# Per-viewer video on protocol 3

Accepted for issue #7. This supersedes the version and shared WebRTC source decisions in the automatic room ADR.

Keep one native capture. Fan out each input frame to independent WebRTC sources and reuse a scaled buffer within that frame. Bound the image by the requested 16:9 rectangle without upscaling. The RTP sender caps frame rate. Fixed profiles disable WebRTC resolution and frame rate adaptation. Bitrate control and frame dropping remain possible.

The session runs one controller per connection. Each new presentation gets a UUID and starts at 1440p120. The viewer sends both preferences with an increasing revision. Keep one queued selection during a change. Only commit the matching acknowledgment. Use the existing filtered LAN channel for all messages, including SDP. Only the original offerer creates offers. Identify each codec negotiation and rollback separately. Verify the answer and check active RTP stats before acknowledging. A quiet source can leave counters stale, so silence alone does not reject a valid answer. Profile changes use sender parameters and the capture sink directly.

Use codecs supported for bidirectional video on both peers. Prefer a hardware backend within each codec. Auto tries AV1, VP9, then H.264. H.265 requires explicit selection and native WebRTC support. Every second compare the delta in encode time per encoded frame with the target frame interval. Network pressure (jitter above 20 ms or RTT above 80 ms) takes priority over encoder pressure. After three overloaded samples, reduce quality for network pressure or try the next automatic codec for encoder pressure, then reduce quality when no further codec is available. Recover one profile after twelve stable samples. Keep the recovered codec until Auto is selected again or sharing restarts.

- Readability follows 1440p120 → 1440p60 → 1440p30 → 1080p30 → 720p30 → 720p15.
- Motion follows 1440p120 → 1080p120 → 1080p60 → 720p60 → 720p30 → 720p15.

The UI and diagnostics distinguish requested preferences, applied targets and receiver measurements. Keep reports local.
