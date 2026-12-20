import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";

const app = process.argv[2];
if (!app) throw new Error("Pass the path to the packaged talkin.app");

function plist(input) {
  return JSON.parse(
    execFileSync("plutil", ["-convert", "json", "-o", "-", "--", "-"], {
      input,
      encoding: "utf8",
    }),
  );
}

execFileSync("codesign", ["--verify", "--strict", app], { stdio: "inherit" });
const signed = execFileSync("codesign", [
  "-d",
  "--entitlements",
  "-",
  "--xml",
  app,
]);
if (
  !signed.length ||
  plist(signed)["com.apple.security.device.audio-input"] !== true
) {
  throw new Error(
    "The signed app lacks the audio-input entitlement required for the microphone prompt.",
  );
}
const info = plist(readFileSync(app + "/Contents/Info.plist"));
if (!info.NSScreenCaptureUsageDescription?.trim()) {
  throw new Error("Missing screen capture usage description.");
}
if (!info.NSMicrophoneUsageDescription?.trim()) {
  throw new Error(
    "The packaged Info.plist lacks a microphone usage description.",
  );
}
console.log(
  "Verified macOS signature, audio input entitlement and microphone and screen capture usage descriptions.",
);
