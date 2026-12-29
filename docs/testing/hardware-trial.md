# Automatic room hardware validation

The user confirmed the earlier Windows–Mac trial. The following checks apply separately to protocol 3. Keep reports, screenshots and recordings local. Use non-sensitive test material.

## Validation status

Apple Silicon development checks include native network identity lookup, synthetic WebRTC loopback with selected local ICE address checks, the 1440p60 and per-codec 1440p120 input probes and a seven-participant single-process mesh. The browser suite uses mocked IPC. These tests do not establish desktop capture performance, hardware acceleration, real speaker output, actual delivered frame rate or acoustic delay.

Still untested for this version are Windows 11 x64 compilation and runtime, physical Windows–Mac calls, real display and audio devices, actual multicast and broadcast across Wi-Fi and Ethernet, mixed DPI, multiple displays, VPN routing, permission changes, native window and tray interaction, login, lock, sleep, cable loss and load recovery. No cross-machine startup, median or P95 audio latency, or physical group performance measurements are available.

## Setup

1. Build the same commit on both systems. Complete [Windows setup](../development/windows.md). Run `pnpm bench:video` once per machine and retain the output. Record hardware, driver and OS versions, display resolution and refresh rate, audio models, sample rates, network type and the Git commit.
2. Connect both machines to a trusted isolated private subnet without client isolation or other active adapters. Disconnect internet after dependency installation. Use headphones and default input/output devices. Grant microphone and local network access. On macOS allow Screen & System Audio Recording for talkin when sharing and relaunch if required.
3. On a fresh profile verify no application discovery, listeners or media before trust. Decline and check process exit. Restart and approve on both systems simultaneously. Verify one link, bidirectional audio within three seconds excluding permission waits and automatic entry on relaunch. Check that the OS reports no microphone use when alone or muted. Deny microphone access, confirm receive-only audio and video, restore access and retry.
4. Repeat with Wi-Fi and Ethernet, VPN active, and two physical interfaces. Inspect native sockets and traffic on each adapter. Distinguish candidate gathering from the selected transport. Block multicast, check broadcast fallback and then test isolation. Change networks while the prompt is open and verify stale consent is rejected. Test a new LAN with the same address range. Forget the LAN and verify fresh consent after restarting.
5. Add participants through six and then a seventh, including duplicate names. Verify each direction, in-call rename, sounds in background, mute retention, simultaneous presenter requests, late viewing and independent departure of the first participant. Start sharing alone, verify the microphone stays off and confirm that the first arrival receives video without restarting the share. Check display capture and microphone release when the last other person leaves.
6. Close, minimize, reopen from tray and relaunch the running app. Test login on trusted and unknown networks, all three languages and both quit paths. Verify process, sockets, devices and tray icon disappear. Lock and unlock, suspend and resume, and unplug and reconnect while sharing. Only voice may automatically return.
7. Test a single and multiple displays at different DPI. Double-click the native surface, toggle with the button and Escape, move the mouse and check the three-second control timeout. Verify aspect ratio, fully visible controls, and return to the previous window when sharing ends.

## Known peer recovery

On an isolated test LAN, let two updated peers connect once. Restart with multicast and broadcast unavailable, then with UDP 47321 unavailable while allowing TCP 47321 and WebRTC media. Verify one link, bidirectional audio and no further direct retries to the connected peer. Repeat with only one peer retaining the network history and with a third peer already connected. Record the time to reconnect and check retry spacing while a peer is offline. Verify that forgetting the LAN or moving to a different LAN with the same prefix prevents reuse of the old addresses. Repeat on Windows pairs and Windows–Apple Silicon pairs.

## Capture a local report

Use Settings → Diagnostics → Save report on each computer before quitting. Each export creates a separate `talkin-<platform>-<timestamp>.json` in Downloads. Up to 900 successful samples are retained across rooms in the running process, approximately one per second per connected peer. Elapsed time is relative to room startup. Reports exclude identifiers, raw signaling, recordings and screen contents. Use a fresh launch with two participants for comparable measurements.

Use `metrics.videoOut.implementation` on the sender and `metrics.videoIn.implementation` on the receiver to identify the actual WebRTC paths. The advertised encoder list alone cannot confirm hardware use. Compare deltas of cumulative packet and frame counters over matching intervals. Use `elapsedMs` for the duration. WebRTC fps describes encoding or decoding. Check actual presentation separately. These independent local clocks cannot measure one-way latency.

## Audio

Use a separate two-input recorder with a shared sampling clock. Record the reference at the sending microphone on the left channel and the receiving device output on the right. Isolate the channels to avoid direct acoustic leakage. Compare the two inputs with the same signal first to check for channel skew. Keep levels below clipping and use a quiet room. A recording made on two independent clocks cannot establish the one-way latency.

Run `pnpm bench:audio` to generate `target/talkin-pulses.wav`. Play this reference into the microphone from a separate source at a comfortable volume. Capture the full sequence with a short lead-in and tail. Save an uncompressed stereo 48 kHz, 16-bit PCM WAV. Run `pnpm bench:audio path/to/recording.wav` and save its JSON output. The tool detects thirty bursts one second apart at a quarter of each channel's peak, ignores repeated threshold crossings within 500 ms, and rejects missing or reversed pairs. Inspect the waveform for false triggers or suppression before accepting a run.

Repeat in both directions at 10 ms, with and without moving video sent by the audio source. The end-to-end goals are median ≤80 ms and P95 ≤120 ms. Compare with the 30–50 ms optimization target. RTT and jitter alone cannot answer this question.

| Source | Opus | Video | Median ms | P95 ms | Lost packets | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| Windows | 10 ms | Off | | | | |
| Windows | 10 ms | On | | | | |
| Mac | 10 ms | Off | | | | |
| Mac | 10 ms | On | | | | |

## Video

With voice active, share a 16:9 desktop at 1920×1080 and then 2560×1440 at 60 Hz. Use a scrolling text window, pointer movements and a repeatable high-motion game scene. For each direction and resolution, warm up for 30 seconds, then run for two minutes and save reports at both ends. Record the codec and implementation strings from each end. Use Task Manager's GPU engine graphs and CPU details on Windows and Activity Monitor plus Instruments on macOS to check utilization. Record video encode/decode engines separately where available. Hardware availability in an OS probe alone is insufficient.

Check legibility, cursor visibility, aspect ratio after resizing, stops and restarts, unplugging a monitor and simultaneous starts. Check both the reported WebRTC rates and visually presented frames. Record audio glitches and any effect of competing GPU work.

| Sender | Target | Observed dimensions / fps | Mb/s | Encoder / decoder | Encode ms | CPU / GPU | Audio impact |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Windows | 1080p60 | | | | | | |
| Windows | 1440p60 | | | | | | |
| Mac | 1080p60 | | | | | | |
| Mac | 1440p60 | | | | | | |

Repeat at 120 Hz where supported. Test each available codec including manual H.265. Record target and received dimensions, FPS, encoded and decoded counts, dropped frames, mean and interval encode time, bitrate and actual encoder. Mark unavailable combinations explicitly. Keep one viewer at 1080p60 with a fixed codec and vary the other viewer across both [Auto ladders](../adr/viewer-video.md). Isolate congestion to one viewer, check three-sample reduction and twelve-sample recovery, then stress encoding separately. Confirm audio continues, failed switches restore the last selection, fullscreen selectors stay visible during keyboard use, and restarting resets both selectors. Verify a 1080p60 source stays within its native limits at 1440p120.
