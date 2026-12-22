import { execFileSync } from "node:child_process";
import { mkdirSync } from "node:fs";

const run = (cmd, ...args) => execFileSync(cmd, args, { stdio: "inherit" });
const pnpm = (...args) => {
  const cli = process.env.npm_execpath;
  // WinGet installs the standalone executable. npm installs a Node script.
  if (process.platform === "win32" && /\.exe$/i.test(cli)) {
    return run(cli, ...args);
  }
  return run(process.execPath, cli, ...args);
};

if (process.platform === "darwin" && process.arch === "arm64") {
  pnpm("desktop", "tauri", "build", "--bundles", "app");
  run(
    process.execPath,
    "tools/verify-macos.mjs",
    "target/release/bundle/macos/talkin.app",
  );
} else if (process.platform === "win32" && process.arch === "x64") {
  pnpm("build");
  mkdirSync("target/release/bundle", { recursive: true });
  run(
    "tar.exe",
    "-a",
    "-cf",
    "target/release/bundle/talkin-win-x64.zip",
    "-C",
    "target/release",
    "talkin.exe",
  );
} else {
  throw new Error("Package on Apple Silicon or Windows x64.");
}
