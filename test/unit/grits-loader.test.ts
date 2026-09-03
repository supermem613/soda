import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { runCli } from "../../src/cli/runCli.js";
import { GRITS_PACKAGE_SPECIFIER, loadConfiguredGrits } from "../../src/grits/loader.js";
import { makeCaptureHost } from "../../src/platform/host.js";

test("enabled grits reports a recoverable error when the package is unavailable", async () => {
  const homeDir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-grits-loader-"));
  const profileDir = path.join(homeDir, ".sd");
  fs.mkdirSync(profileDir, { recursive: true });
  fs.writeFileSync(
    path.join(profileDir, "config.json"),
    `${JSON.stringify({ version: 1, grits: { enabled: "true" } }, null, 2)}\n`,
    "utf8",
  );
  const cap = makeCaptureHost({ homeDir });

  const code = await runCli(["schema", "-s"], cap.host);

  assert.equal(code, 1);
  assert.match(cap.stdout(), /soda: grits is enabled but @supermem613\/grits could not be loaded\./);
  assert.match(cap.stdout(), /Install @supermem613\/grits or set grits\.enabled false in the profile config\./);
});

test("enabled grits imports the allowlisted package specifier", async () => {
  const homeDir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-grits-loader-"));
  const profileDir = path.join(homeDir, ".sd");
  fs.mkdirSync(profileDir, { recursive: true });
  fs.writeFileSync(
    path.join(profileDir, "config.json"),
    `${JSON.stringify({ version: 1, grits: { enabled: "true" } }, null, 2)}\n`,
    "utf8",
  );
  const loaded = { git: {} };
  const requested: string[] = [];

  const result = await loadConfiguredGrits({
    homeDir,
    importModule: async (specifier) => {
      requested.push(specifier);
      return loaded;
    },
  });

  assert.deepEqual(requested, [GRITS_PACKAGE_SPECIFIER]);
  assert.equal(result, loaded);
});

test("the config command can disable grits when the package is unavailable", async () => {
  const homeDir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-grits-loader-"));
  const profileDir = path.join(homeDir, ".sd");
  fs.mkdirSync(profileDir, { recursive: true });
  fs.writeFileSync(
    path.join(profileDir, "config.json"),
    `${JSON.stringify({ version: 1, grits: { enabled: "true" } }, null, 2)}\n`,
    "utf8",
  );
  const cap = makeCaptureHost({ homeDir });

  const code = await runCli(["config", "set", "grits.enabled", "false", "-p"], cap.host);

  assert.equal(code, 0, cap.stdout());
  assert.equal(
    JSON.parse(fs.readFileSync(path.join(profileDir, "config.json"), "utf8")).grits.enabled,
    "false",
  );
});
