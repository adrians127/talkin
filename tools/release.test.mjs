import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { nextTag, stamp } from "./release.mjs";

test("release increments reset only less significant numbers", () => {
  assert.equal(nextTag("v1.9.9", "patch"), "v1.9.10");
  assert.equal(nextTag("v1.9.9", "minor"), "v1.10.0");
  assert.equal(nextTag("v1.9.9", "major"), "v2.0.0");
  assert.equal(nextTag("v0.1.0", "patch"), "v0.1.1");
});

test("reject malformed tags, unsupported increments and overflow", () => {
  for (const tag of ["v01.0.0", "v1.0.0-beta", "1.0", "v1.2.65535"]) {
    assert.throws(() => nextTag(tag, "patch"));
  }
  assert.throws(() => nextTag("v1.2.3", "other"));
});

test("stamp the desktop metadata and only the app entry in Cargo.lock", (t) => {
  const root = mkdtempSync(join(tmpdir(), "talkin-release-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const json = [
    "package.json",
    "apps/desktop/package.json",
    "apps/desktop/src-tauri/tauri.conf.json",
  ];
  const cargo = "apps/desktop/src-tauri/Cargo.toml";
  for (const file of [...json, cargo, "Cargo.lock"])
    cpSync(file, join(root, file));
  const read = (file) => readFileSync(join(root, file), "utf8");
  const lock = read("Cargo.lock");
  stamp("v2.3.4", root);
  for (const file of json)
    assert.equal(JSON.parse(read(file)).version, "2.3.4");
  assert.match(read(cargo), /^version = "2\.3\.4"/m);
  assert.match(read("Cargo.lock"), /name = "talkin"\r?\nversion = "2\.3\.4"/);
  assert.equal(
    read("Cargo.lock"),
    lock.replace(
      /(name = "talkin"\r?\nversion = ")[^"]+/,
      (_, prefix) => prefix + "2.3.4",
    ),
  );
});
