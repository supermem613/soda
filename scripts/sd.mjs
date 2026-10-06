#!/usr/bin/env node

import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const repositoryRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const executable = process.platform === "win32" ? "sd.exe" : "sd";
const candidates = [
  resolve(repositoryRoot, "rust", "target", "release", executable),
  resolve(repositoryRoot, "rust", "target", "debug", executable),
];
const binary = candidates.find(existsSync);

if (!binary) {
  console.error("Rust sd binary not found. Run `npm run build` first.");
  process.exit(1);
}

const result = spawnSync(binary, process.argv.slice(2), {
  stdio: "inherit",
  windowsHide: false,
});

if (result.error) {
  console.error(`Failed to start Rust sd binary: ${result.error.message}`);
  process.exit(1);
}

process.exit(result.status ?? 1);
