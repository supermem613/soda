import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { getRepositoryRoot } from "../support/repoRoot.js";

const LIVE_ROOT = getRepositoryRoot(import.meta.url);

function runOxlint(args: string[]) {
  // npm exec + shell on Windows paid ~1.5s extra per spawn vs node oxlint/bin.
  const oxlintBin = path.join(LIVE_ROOT, "node_modules", "oxlint", "bin", "oxlint");
  return spawnSync(process.execPath, [oxlintBin, ...args], {
    cwd: LIVE_ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
}

function intentMessagesFromSodaBans(): string[] {
  const raw = fs.readFileSync(path.join(LIVE_ROOT, "tools/oxlint/soda-bans/index.ts"), "utf8");
  return [...raw.matchAll(/_MESSAGE =\s*"([^"]+)"/g)].map((match) => match[1]);
}

describe("oxlint soda bans", () => {
  it("fails intentional fixtures with the soda-bans architecture-ban messages", () => {
    const run = runOxlint(["-c", "oxlint.config.ts", "fixtures/soda-bans"]);
    const output = `${run.stdout}\n${run.stderr}`;
    assert.notEqual(run.status, 0, `oxlint must fail the bad fixtures:\n${output}`);
    for (const message of intentMessagesFromSodaBans()) {
      assert.match(output, new RegExp(message.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    }
  });
});
