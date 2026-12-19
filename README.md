# talkin

A local two-computer prototype for measuring WebRTC voice and screen sharing on Apple Silicon and Windows 11 x64. No account, external signaling service, STUN, TURN or telemetry is configured. The first dependency install and platform builds need internet access.

**Use an isolated, trusted LAN.** A host accepts the first compatible peer on the selected subnet. Anyone there could join, hear your microphone and see your shared screen. Signaling does not authenticate identity. The app filters exchanged ICE addresses, but strict native interface confinement is unverified. Disconnect VPNs and other networks during tests.

## Start a call

1. Open talkin on both machines. Choose the active private IPv4 interface. Select the same Opus duration on each. Start with 20 ms.
2. On one computer choose **Host**, approve the LAN and click **Start hosting**. Allow microphone and local network access. The microphone is enabled when the call connects.
3. On the other choose **Join**, enter the host's displayed IPv4 address, approve the LAN and click **Join call**. Check both peer addresses.
4. Use **Mute** to silence your microphone. **Share screen** sends the selected display and cursor. A single display is selected automatically. Grant screen recording access if prompted. The receiver opens a native video area automatically.
5. Use **Stop sharing** before switching presenters. Choose **Leave call** or quit before leaving the machine unattended. Minimizing keeps the call active. This prototype does not implement automatic screen-lock suspension.

To compare test runs, click **Save report** while connected or **Save last report** after leaving. The app writes a JSON file in Downloads. The latest 900 samples stay in memory until the next connection attempt or exit. The report excludes IP addresses, recordings and screen images. See the [measurement procedure](docs/testing/hardware-trial.md).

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

### macOS microphone troubleshooting

Quit any earlier copy of talkin before launching the new app. When you choose **Start hosting** or **Join call**, approve microphone access in the system prompt. If you previously denied it, open **System Settings → Privacy & Security → Microphone**, enable talkin and relaunch the app.

Run `node tools/verify-macos.mjs target/release/bundle/macos/talkin.app` to check a local build. The packaging command runs the same check. A hardened build needs the [audio input entitlement](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.device.audio-input) in its signature as well as a microphone usage description in the bundled Info.plist.

## Scope and evidence

This is the foundation and media trial. Cross-machine acceptance is pending. Automatic discovery, mesh calls, remembered networks, device selection, global shortcuts, additional languages and adaptive quality follow the hardware trial. No release tag has been assigned.

- [Native pipeline and decisions](docs/adr/native-media.md)
- [LAN signaling and limitations](docs/adr/manual-lan-signaling.md)
- [M1 and RTX 5080 measurements](docs/testing/rtc-loopback.md)
- [Windows build and transfer](docs/development/windows.md)
- [Two-machine acceptance procedure](docs/testing/hardware-trial.md)
