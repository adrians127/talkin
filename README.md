# talkin

Open talkin on computers on the same trusted private IPv4 LAN to join one shared voice room. There are no accounts, pairing codes, servers, STUN, TURN or telemetry. Calls work offline. The initial dependency install and platform builds need internet access.

**Use a trusted LAN.** Anyone running talkin there can join, hear you and see a shared display. Signaling does not authenticate people. Network identities can be imitated. The app checks the selected local ICE address, but the native binding may gather additional candidates. Use an isolated test network until multi-interface behavior is verified.

## Start a call

1. Run the same protocol 3 build on every computer. The old Host/Join prototype is incompatible. Approve the network, selecting the physical adapter if necessary. Declining quits. A reliably identified LAN is remembered locally. Otherwise expect another prompt next time.
2. Allow local network access. The room starts with the microphone idle. You can mute before anyone arrives. When someone joins, allow microphone access to speak. Without access you can listen and watch, then retry.
3. Choose **Share screen** to present, even before anyone joins. New arrivals see your screen automatically. Sharing stops when the last viewer leaves. If necessary choose a monitor and grant screen recording access. One person presents at a time. Double-click the image or use the fullscreen button to expand it. Move the pointer to reveal controls and press Escape to return.
4. Closing the window keeps the call active. Use the menu bar or tray to restore the window, control the microphone, stop sharing or quit. **Leave call** quits the app. A lock, sleep or lost network ends the session. Rejoining does not restart sharing.
5. In **Settings**, change your nickname, language, sounds or login startup. **Forget network** leaves the room and removes consent. **Diagnostics** shows live statistics and saves a local JSON report in Downloads. The last 900 samples exclude recordings, images, names and addresses.

After a successful call, talkin remembers up to 16 peer IPv4 addresses locally for each recognized, approved LAN. If discovery misses a peer, talkin automatically tries its last address over UDP and then TCP. Update both computers and connect once to teach them each other's addresses. **Forget network** clears those addresses. If both addresses change, ordinary discovery must work again.

If other users are missing, check both builds, subnet, Wi-Fi client isolation and firewall rules. Allow TCP and UDP port 47321 and dynamic WebRTC UDP on the trusted LAN only. Discovery uses 239.255.47.21 with TTL 1 and subnet broadcast. Never forward these ports to the internet.

## Windows GPU video

On Windows 11 x64 with supported NVIDIA hardware, capture, scaling, NVENC,
NVDEC and local preview use D3D11. Hardware video errors offer a local
choice to continue with H.264 on CPU up to 1080p30 for this share.
Stopping clears the choice. See the [GPU decision](docs/adr/gpu-video.md).

## Watching a screen

Choose video quality and codec independently below the video, including in fullscreen. Each viewer starts with Auto readability and Auto codec on every new share. Readability prioritizes text detail and motion prioritizes frame rate. Auto codec tries AV1, VP9 and H.264 in order. H.265 is manual when both peers support it. Disabled choices indicate missing WebRTC support.

The numbers beside the controls come from the receiver. Fixed profiles cap resolution and FPS without enlarging the source or adding frames. A slower source, busy encoder or poor network can reduce delivered FPS. A 1440p120 target depends on hardware and source content. See the [adaptation rules](docs/adr/viewer-video.md).

## Build from the repository root

Use Rust stable with rustfmt and Clippy, Node 24, pnpm 10.33.4, and the platform tools in the [Windows handoff](docs/development/windows.md) or Xcode Command Line Tools on macOS 14+ Apple Silicon. Keep Cargo's default target path. Chrome is used for browser tests by default.

```sh
pnpm install --frozen-lockfile
pnpm check
pnpm test:integration
pnpm test:e2e
pnpm dev
```

The native tests use local sockets and need an active private IPv4 LAN. They generate media without opening your microphone or screen. Browser tests use mocked IPC. For a separate Chromium installation set PLAYWRIGHT_CHANNEL=chromium and run pnpm exec playwright install chromium.

| Command                 | Result                                                                                                                   |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------ |
| pnpm build              | Release executable in target/release                                                                                     |
| pnpm package            | Ad hoc signed target/release/bundle/macos/talkin.app or target/release/bundle/talkin-win-x64.zip on the corresponding OS |
| pnpm check              | Formatting, lint, type checks, frontend and Rust tests                                                                   |
| pnpm format / pnpm lint | Apply formatting / run ESLint and Clippy                                                                                 |
| pnpm contracts          | Regenerate TypeScript types from Rust                                                                                    |
| pnpm bench:audio        | Write the reference WAV. Pass a recording path to measure latency                                                        |
| pnpm bench:video        | Probe OS codecs and run the synthetic 1440p test                                                                         |

The macOS build has an ad hoc signature and no notarization. A different Mac may warn or block it. Build locally on that Mac if needed.

### macOS screen sharing

Quit the old process from the menu bar and launch the new app after rebuilding. An ad hoc build can lose access even when the Screen & System Audio Recording toggle is on. If macOS does not recognize the current build’s grant, choose the display in the system picker when you click **Share screen**. Cancel to stay in the call without sharing.

### macOS microphone troubleshooting

Quit any earlier copy of talkin before launching the new app. When the first other participant connects, approve microphone access in the system prompt. If you previously denied it, open **System Settings → Privacy & Security → Microphone**, enable talkin and relaunch the app.

Run `node tools/verify-macos.mjs target/release/bundle/macos/talkin.app` to check a local build. The packaging command runs the same check. A hardened build needs the [audio input entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.device.audio-input) in its signature as well as a microphone usage description in the bundled Info.plist.

## Scope and evidence

The user confirmed acceptance of the earlier Windows–Mac prototype. The automatic room has its own [hardware validation checklist](docs/testing/hardware-trial.md). The three-second startup and audio latency goals still require measurements. Private trial reports and recordings stay local.

- [Automatic room and network trust](docs/adr/automatic-room.md)
- [Reconnecting to known LAN peers](docs/adr/known-lan-peers.md)
- [Native pipeline and decisions](docs/adr/native-media.md)
- [Historical manual signaling](docs/adr/manual-lan-signaling.md)
- [M1 and RTX 5080 measurements](docs/testing/rtc-loopback.md)
- [Windows build and transfer](docs/development/windows.md)
- [Two-machine acceptance procedure](docs/testing/hardware-trial.md)

## Publish a release

In **Actions → Release → Run workflow**, select **main** and choose the increment.
Starting from `v0.1.0`, **patch** gives `v0.1.1`, **minor** gives `v0.2.0` and **major** gives `v1.0.0`.
The workflow requires a newer commit than the latest stable release.

If GitHub cannot assign a hosted Mac, Talkin automatically retries the macOS job up to five times. The same run keeps its Windows package and version. Manual reruns count toward the limit. Build errors and manual cancellations stop the release.

After both builds pass verification, GitHub publishes `talkin-macos-arm64.zip` and `talkin-win-x64.zip` with a changelog generated from merged pull requests since the previous release. The tag points to the selected commit. Release versions are applied in CI only. To reproduce a tagged build locally, check out the tag in a clean worktree, install dependencies, run `node tools/release.mjs stamp vX.Y.Z` with that tag, then run `pnpm package`.
