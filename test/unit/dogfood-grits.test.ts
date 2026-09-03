import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { runNodeSync } from "../support/childProcess.js";

function findRepoRoot(start: string): string {
  let current = start;
  for (;;) {
    if (
      fs.existsSync(path.join(current, ".git")) &&
      fs.existsSync(path.join(current, "scripts", "bundle.mjs"))
    ) {
      return current;
    }
    const parent = path.dirname(current);
    if (parent === current) {
      throw new Error("could not find soda repository root");
    }
    current = parent;
  }
}

const repoRoot = findRepoRoot(path.dirname(fileURLToPath(import.meta.url)));
const scriptPath = path.join(repoRoot, "scripts", "dogfood-grits.mjs");

test("dogfood:grits:on defaults to the profile repos/grits checkout", () => {
  const manifest = JSON.parse(fs.readFileSync(path.join(repoRoot, "package.json"), "utf8"));
  assert.equal(manifest.scripts["dogfood:grits:on"], "node scripts/dogfood-grits.mjs");
  assert.equal(manifest.scripts["dogfood:grits:off"], "node scripts/dogfood-grits.mjs --off");

  const homeDir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-dogfood-grits-"));
  const expectedPackage = path.join(homeDir, "repos", "grits", "package.json");
  const result = runNodeSync(
    [scriptPath],
    repoRoot,
    {
      ...process.env,
      HOME: homeDir,
      USERPROFILE: homeDir,
    },
  );

  assert.equal(result.status, 1);
  assert.match(`${result.stdout}\n${result.stderr}`, /soda: grits dogfood package not found at /);
  assert.match(`${result.stdout}\n${result.stderr}`, new RegExp(expectedPackage.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
});

test("dogfood:grits:off disables the profile switch", () => {
  const homeDir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-dogfood-grits-off-"));
  const result = runNodeSync(
    [scriptPath, "--off"],
    repoRoot,
    {
      ...process.env,
      HOME: homeDir,
      USERPROFILE: homeDir,
    },
  );

  assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
  const config = JSON.parse(fs.readFileSync(path.join(homeDir, ".sd", "config.json"), "utf8"));
  assert.equal(config.grits.enabled, "false");
});
