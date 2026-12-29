import assert from "node:assert/strict";
import { cpSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { nextTag, stamp } from "./release.mjs";
import { retryRelease } from "./retry-release.mjs";

test("release increments reset only less significant numbers", () => {
  assert.equal(nextTag("v1.9.9", "patch"), "v1.9.10");
  assert.equal(nextTag("v1.9.9", "minor"), "v1.10.0");
  assert.equal(nextTag("v1.9.9", "major"), "v2.0.0");
  assert.equal(nextTag("v0.1.0", "patch"), "v0.1.1");
});

function releaseAttempt(attempt = 1) {
  const run = {
    id: 123,
    run_attempt: attempt,
    event: "workflow_dispatch",
    head_branch: "main",
    status: "completed",
    conclusion: "failure",
  };
  const mac = {
    id: 456,
    name: "package (macos-15, talkin-macos-arm64)",
    conclusion: "cancelled",
    runner_id: 0,
    runner_name: "",
    steps: [],
    check_run_url: "https://api.github.com/repos/example/talkin/check-runs/789",
  };
  const jobs = [
    mac,
    { name: "plan", conclusion: "success" },
    { name: "package (windows-2022, talkin-win-x64)", conclusion: "success" },
    { name: "publish", conclusion: "skipped" },
  ];
  const notes = [
    {
      annotation_level: "failure",
      message:
        "The job was not acquired by Runner of type hosted even after multiple attempts",
    },
  ];
  const latest = { ...run };
  const posts = [];
  function api(path, method = "GET") {
    if (method === "POST") return posts.push(path);
    switch (path) {
      case `actions/runs/123/attempts/${attempt}/jobs`:
        return { jobs };
      case "check-runs/789/annotations":
        return notes;
      case "actions/workflows/release.yml/runs?branch=main&event=workflow_dispatch&per_page=1":
        return { workflow_runs: [latest] };
      default:
        assert.fail(path);
    }
  }
  return { run, mac, jobs, notes, latest, api, posts };
}

test("retry only the unassigned Mac for up to five additional attempts", () => {
  for (let attempt = 1; attempt <= 6; attempt++) {
    const { run, api, posts } = releaseAttempt(attempt);
    retryRelease(run, api);
    assert.deepEqual(posts, attempt <= 5 ? ["actions/jobs/456/rerun"] : []);
  }
});

test("never retry a build, manual cancellation or unrelated failure", () => {
  for (const change of [
    ({ run }) => (run.event = "push"),
    ({ run }) => (run.head_branch = "feature"),
    ({ run }) => (run.conclusion = "cancelled"),
    ({ run }) => (run.conclusion = "success"),
    ({ mac }) => (mac.runner_id = 42),
    ({ mac }) => (mac.runner_name = "hosted Mac"),
    ({ mac }) => mac.steps.push({ name: "checkout" }),
    ({ mac }) => (mac.conclusion = "failure"),
    ({ jobs }) => (jobs[1].conclusion = "failure"),
    ({ jobs }) => (jobs[2].conclusion = "failure"),
    ({ jobs }) => (jobs[3].conclusion = "failure"),
    ({ notes }) => (notes.length = 0),
    ({ notes }) => (notes[0].annotation_level = "notice"),
    ({ notes }) => (notes[0].message = "Internal server error"),
    ({ latest }) => latest.id++,
    ({ latest }) => latest.run_attempt++,
    ({ latest }) => (latest.status = "in_progress"),
    ({ latest }) => (latest.conclusion = "success"),
  ]) {
    const fixture = releaseAttempt();
    change(fixture);
    retryRelease(fixture.run, fixture.api);
    assert.deepEqual(fixture.posts, [], String(change));
  }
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
