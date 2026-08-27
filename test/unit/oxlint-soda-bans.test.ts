import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { getRepositoryRoot } from "../support/repoRoot.js";

const LIVE_ROOT = getRepositoryRoot(import.meta.url);

function intentMessagesFromEslint(): string[] {
  const raw = fs.readFileSync(path.join(LIVE_ROOT, "eslint.config.js"), "utf8");
  // These strings are the ESLint architecture-ban contract. Oxlint must repeat them.
  return [...raw.matchAll(/message:\s*"([^"]+)"/g)].map((match) => match[1]);
}

describe("oxlint soda bans", () => {
  it("fails intentional fixtures with the ESLint architecture-ban messages", () => {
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
    for (const message of intentMessagesFromEslint()) {
      assert.match(output, new RegExp(message.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    }
  });
});
