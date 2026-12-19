# Two-machine hardware trial

**Status** · Pending Windows 11 NVIDIA and Apple Silicon hardware measurements. Keep recordings and reports local. Use non-sensitive test material.

## Setup

1. Build the same commit on both systems. Complete [Windows setup](../development/windows.md). Run `pnpm bench:video` once per machine and retain the output. Record hardware, driver and OS versions, display resolution and refresh rate, audio models, sample rates, network type and the Git commit.
2. Connect both machines to a trusted isolated private subnet without client isolation or other active adapters. Disconnect internet after dependency installation. Use headphones and default input/output devices. Grant microphone and local network access. On macOS allow Screen & System Audio Recording for talkin when sharing and relaunch if required.
3. Start talkin on both computers. Compare the selected addresses and subnet prefixes. Host on one, join by its IP on the other. The host accepts a single compatible client. Confirm bidirectional voice and the displayed addresses. Verify mute, unmute, stop, leave, port release and rejoining. Repeat with the host reversed.
4. Deny a permission, retry after restoring it and check the visible error. Unplug the LAN during sharing and verify the peer leaves and capture ends. The prototype requires explicit reconnection. Stop sharing and quit before locking a computer.

## Audio

Use a separate two-input recorder with a shared sampling clock. Record the reference at the sending microphone on the left channel and the receiving device output on the right. Isolate the channels to avoid direct acoustic leakage. Compare the two inputs with the same signal first to check for channel skew. Keep levels below clipping and use a quiet room. A recording made on two independent clocks cannot establish the one-way latency.

Run `pnpm bench:audio` to generate `target/talkin-pulses.wav`. Play this reference into the microphone from a separate source at a comfortable volume. Capture the full sequence with a short lead-in and tail. Save an uncompressed stereo 48 kHz, 16-bit PCM WAV. Run `pnpm bench:audio path/to/recording.wav` and save its JSON output. The tool detects thirty bursts one second apart at a quarter of each channel's peak, ignores repeated threshold crossings within 500 ms, and rejects missing or reversed pairs. Inspect the waveform for false triggers or suppression before accepting a run.

Repeat in both directions for each packet duration, with and without moving video sent by the audio source. Select the same duration in both apps. The end-to-end goals are median ≤80 ms and P95 ≤120 ms. Compare with the 30–50 ms optimization target. RTT and jitter alone cannot answer this question.

| Source | Opus | Video | Median ms | P95 ms | Lost packets | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Windows | 10 ms | Off | | | | |
| Windows | 10 ms | On | | | | |
| Windows | 20 ms | Off | | | | |
| Windows | 20 ms | On | | | | |
| Mac | 10 ms | Off | | | | |
| Mac | 10 ms | On | | | | |
| Mac | 20 ms | Off | | | | |
| Mac | 20 ms | On | | | | |

## Video

With voice active, share a 16:9 desktop at 1920×1080 and then 2560×1440 at 60 Hz. Use a scrolling text window, pointer movements and a repeatable high-motion game scene. For each direction and resolution, warm up for 30 seconds, then sample the live metrics every five seconds for two minutes. Record the codec and implementation strings from each end. Use Task Manager's GPU engine graphs and CPU details on Windows and Activity Monitor plus Instruments on macOS to check utilization. Record video encode/decode engines separately where available. Hardware availability in an OS probe alone is insufficient.

Check legibility, cursor visibility, aspect ratio after resizing, stops and restarts, unplugging a monitor and simultaneous starts. Check both the reported WebRTC rates and visually presented frames. Record audio glitches and any effect of competing GPU work.

| Sender | Target | Observed dimensions / fps | Mb/s | Encoder / decoder | Encode ms | CPU / GPU | Audio impact |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Windows | 1080p60 | | | | | | |
| Windows | 1440p60 | | | | | | |
| Mac | 1080p60 | | | | | | |
| Mac | 1440p60 | | | | | | |

Record H.264, VP9 and AV1 as observed, unsupported or untested on each device. Only the negotiated codec is tested by a call. Investigate a native encoder bridge if Windows falls back to software. Review the results before choosing the binding version, packet duration, codec order or proceeding to automatic discovery and the full UI.
