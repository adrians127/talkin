import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

function parseTag(tag) {
  if (!/^v(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(tag)) {
    throw new Error("Expected a stable vMAJOR.MINOR.PATCH tag");
  }
  const parts = tag.slice(1).split(".").map(Number);
  // Each Windows version component must fit in a 16-bit word.
  if (parts.some((part) => part > 65535)) {
    throw new Error("Version exceeds Windows package limits");
  }
  return parts;
}

export function nextTag(tag, bump) {
  const parts = parseTag(tag);
  const index = ["major", "minor", "patch"].indexOf(bump);
  if (index < 0) throw new Error("Unknown version increment");
  parts[index]++;
  parts.fill(0, index + 1);
  const next = "v" + parts.join(".");
  parseTag(next);
  return next;
}

export function stamp(tag, root = ".") {
  parseTag(tag);
  const version = tag.slice(1);
  const desktop = "apps/desktop";
  const native = desktop + "/src-tauri";
  for (const file of [
    "package.json",
    desktop + "/package.json",
    native + "/tauri.conf.json",
  ]) {
    const path = resolve(root, file);
    const data = JSON.parse(readFileSync(path, "utf8"));
    if (typeof data.version !== "string")
      throw new Error("Missing version in " + file);
    data.version = version;
    writeFileSync(path, JSON.stringify(data, null, 2) + "\n");
  }
  for (const [file, pattern] of [
    [native + "/Cargo.toml", /^(version = ")[^"]+"/m],
    ["Cargo.lock", /^(name = "talkin"\r?\nversion = ")[^"]+"/m],
  ]) {
    const path = resolve(root, file);
    const text = readFileSync(path, "utf8");
    if (!pattern.test(text))
      throw new Error("Missing talkin version in " + file);
    writeFileSync(
      path,
      text.replace(pattern, (_, prefix) => prefix + version + '"'),
    );
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const [, , command, tag, bump] = process.argv;
  if (command === "next") console.log(nextTag(tag, bump));
  else if (command === "stamp") stamp(tag);
  else throw new Error("Expected next or stamp");
}
