import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { getRepositoryRoot } from "../support/repoRoot.js";

const LIVE_ROOT = getRepositoryRoot(import.meta.url);

function intentMessagesFromSodaBans(): string[] {
  const raw = fs.readFileSync(path.join(LIVE_ROOT, "tools/oxlint/soda-bans/index.ts"), "utf8");
  return [...raw.matchAll(/_MESSAGE =\s*"([^"]+)"/g)].map((match) => match[1]);
}

describe("oxlint soda bans", () => {
  it("fails intentional fixtures with the soda-bans architecture-ban messages", () => {
    const run = spawnSync(
      "npm",
      ["exec", "--", "oxlint", "-c", "oxlint.config.ts", "fixtures/soda-bans"],
      {
        cwd: LIVE_ROOT,
        encoding: "utf8",
        shell: process.platform === "win32",
      },
    );
    const output = `${run.stdout}\n${run.stderr}`;
    assert.notEqual(run.status, 0, `oxlint must fail the bad fixtures:\n${output}`);
    for (const message of intentMessagesFromSodaBans()) {
      assert.match(output, new RegExp(message.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    }
  });
});
