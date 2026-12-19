# Windows 11 x64 handoff

Build on Windows to produce the portable ZIP. You can clone the public repository or use the local handoff archive. Both include source, history and lockfiles.

## Clone from GitHub

After [preparing the PC](#prepare-the-pc), run these commands in Developer PowerShell, then follow the [build steps](#build-and-test).

```powershell
git clone https://github.com/adrians127/talkin.git
Set-Location talkin
```

If you used a pre-GitHub bundle, clone into a new directory and keep the old checkout for any local work. The public history uses different commit IDs.

For later updates in a clean GitHub checkout on `main`, run `git pull --ff-only` and repeat the build steps.

## Update an existing Windows checkout from a bundle

Keep your Windows branch intact and create a local trial branch. Close the prior copy of talkin before rebuilding. Run the following in a clean Windows checkout with the extracted `talkin.bundle` in its parent directory. Stop if Git reports uncommitted changes or any command fails.

```powershell
git status --short
git bundle verify ..\talkin.bundle
git fetch ..\talkin.bundle refs/heads/main
git log -5 --oneline FETCH_HEAD
git switch -c trial/call-report FETCH_HEAD
pnpm install --frozen-lockfile
pnpm check
pnpm test:integration
pnpm test:e2e
pnpm package
```

Launch `target\release\talkin.exe`. Select **Host** on one computer and **Join** on the other. When the test ends, use **Save last report** before reconnecting. The two-machine test instructions are in `docs/testing/hardware-trial.md`. The update adds local report export and keeps the existing signaling protocol.

## Prepare the PC

Use a Windows 11 x64 machine with a current NVIDIA driver and a 2560×1440 or larger display for the high resolution trial. Install Git, Visual Studio 2022 Build Tools with Desktop development with C++, MSVC x64 and a Windows 11 SDK with C++/WinRT, WebView2 Runtime, Rust through rustup, Node 24 and pnpm 10.33.4. Use Developer PowerShell for VS with x64 tools. Keep the checkout path short. Leave CARGO_TARGET_DIR and CARGO_BUILD_TARGET unset. Install Chrome for the default Playwright project.

## Clone from a local bundle

Extract the handoff and run from its directory. Use a new destination directory. Remove the local bundle remote only when cloning from a bundle.

```powershell
git clone --branch main .\talkin.bundle talkin
Set-Location talkin
git remote remove origin
```

## Build and test

Run these commands from the repository root.

```powershell
git log -1 --oneline
rustup override set stable-x86_64-pc-windows-msvc
rustup component add clippy rustfmt
rustc -vV
node --version
pnpm --version
pnpm install --frozen-lockfile
cargo fetch --locked
pnpm check
pnpm test:integration
pnpm test:e2e
pnpm bench:video
pnpm package
```

Stop at a failed command and keep its output. The first debug and release builds fetch the pinned native WebRTC archive from LiveKit. If Cargo cannot download it, check internet access to GitHub Releases. After building, disconnect internet while keeping the private LAN up.

### Windows build notes

- Keep the repository's `.cargo/config.toml` when copying the source. It selects the static MSVC runtime for the Windows x64 target to match LiveKit's prebuilt WebRTC. This also applies to the native tests and benchmark tools. If the linker reports `LNK2038` with `MT_StaticRelease` and `MD_DynamicRelease`, check for overriding `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS` or C++ flags in the shell.
- The native capture code uses `roapi.h` and the C++/WinRT headers from the Windows SDK. Check that `cl.exe` and `rc.exe` resolve in the x64 developer shell.
- Run `pnpm package` from the repository root. The packaging script supports the standalone Windows `pnpm.exe` from WinGet and the JavaScript CLI distributed by npm.

### Portable release

Extract `target\release\bundle\talkin-win-x64.zip` and launch talkin.exe. This prototype expects WebView2 on the destination. Check that the release opens on the second PC without a developer shell. The build is unsigned. Record any missing runtime, driver, signing or native compilation errors. See the [Windows loopback results](../testing/rtc-loopback.md) for the observed software encoding path and pending hardware checks.

## Connect

Use the [hardware trial](../testing/hardware-trial.md) in the checkout. Select the private network profile for the test LAN. If Windows Firewall prompts, allow the specific test executable on that private network. The host needs inbound TCP 47321 and both peers need dynamic UDP for WebRTC. Keep rules scoped to the local subnet. No router port forwarding or public access is needed. In Privacy & security, check microphone access for desktop apps.

If a call stalls, check that the host is listening, both IPs belong to the same prefix and Wi-Fi client isolation is off. Close other copies before retrying. Check for additional interfaces such as virtual switches. If capture ends after a resolution change, reselect the display. For silent audio check the default Windows input and output and reconnect after changing devices.

To return committed fixes locally, use `git bundle create ..\talkin-return.bundle HEAD`. Copy the bundle back and inspect it on a separate review branch before integrating.
