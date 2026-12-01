import assert from "node:assert/strict";
import fs from "node:fs";
import test from "node:test";

const repoRoot = new URL("../../../", import.meta.url);
const extensionSource = fs.readFileSync(new URL("../src/extension.ts", import.meta.url), "utf8");
const sodaCoreSource = fs.readFileSync(new URL("../src/sodaCore.ts", import.meta.url), "utf8");
const cargoToml = fs.readFileSync(new URL("Cargo.toml", repoRoot), "utf8");
const rustLib = fs.readFileSync(new URL("src/lib.rs", repoRoot), "utf8");
const gitignore = fs.readFileSync(new URL(".gitignore", repoRoot), "utf8");

function parseSemver(version) {
  return version.split(".").map((part) => Number.parseInt(part, 10));
}

function compareSemver(left, right) {
  const a = parseSemver(left);
  const b = parseSemver(right);
  for (let index = 0; index < Math.max(a.length, b.length); index += 1) {
    const diff = (a[index] ?? 0) - (b[index] ?? 0);
    if (diff !== 0) {
      return diff;
    }
  }
  return 0;
}

test("extension imports hand-maintained sodaCore contract helper", () => {
  assert.match(extensionSource, /from "\.\/sodaCore\.js";/);
});

test("extension SCHEMA_VERSION matches native Rust CLI SCHEMA_VERSION", () => {
  const tsMatch = sodaCoreSource.match(/const SCHEMA_VERSION = (\d+);/);
  const rustMatch = rustLib.match(/pub const SCHEMA_VERSION:\s*u8\s*=\s*(\d+);/);
  assert.ok(tsMatch, "extensions/vscode/src/sodaCore.ts must define SCHEMA_VERSION");
  assert.ok(rustMatch, "src/lib.rs must define pub const SCHEMA_VERSION");
  assert.equal(Number(tsMatch[1]), Number(rustMatch[1]));
});

test("MINIMUM_SD_VERSION targets the native 1.x CLI and does not exceed Cargo.toml", () => {
  const minMatch = extensionSource.match(/const MINIMUM_SD_VERSION = "(\d+\.\d+\.\d+)";/);
  const cargoMatch = cargoToml.match(/^version = "(\d+\.\d+\.\d+)"/m);
  assert.ok(minMatch, "extension.ts must define MINIMUM_SD_VERSION");
  assert.ok(cargoMatch, "Cargo.toml must define package version");
  assert.ok(
    compareSemver(minMatch[1], "1.0.0") >= 0,
    `MINIMUM_SD_VERSION (${minMatch[1]}) must be at least 1.0.0`,
  );
  assert.ok(
    compareSemver(minMatch[1], cargoMatch[1]) <= 0,
    `MINIMUM_SD_VERSION (${minMatch[1]}) must not exceed Cargo.toml (${cargoMatch[1]})`,
  );
});

test("repository .gitignore ignores extension dist output", () => {
  const lines = gitignore.split(/\r?\n/).map((line) => line.trim());
  assert.ok(lines.includes("dist/"), ".gitignore must ignore dist/");
});
