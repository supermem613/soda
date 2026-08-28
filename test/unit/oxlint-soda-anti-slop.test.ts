import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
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

const MOCK_CALL_ORDER_MESSAGE =
  "Do not assert mock call order or call counts. Assert observable behavior.";
const PRIVATE_IMPORT_MESSAGE =
  "Do not import private internals from tests. Use the public interface.";
const COMPLEXITY_CEILING_MESSAGE = "Maximum allowed is 80";

describe("oxlint soda-anti-slop", () => {
  it("fails intentional fixtures with the soda-anti-slop change-detector messages", () => {
    const run = runOxlint(["-c", "oxlint.config.ts", "fixtures/soda-anti-slop"]);
    const output = `${run.stdout}\n${run.stderr}`;
    assert.match(output, new RegExp(MOCK_CALL_ORDER_MESSAGE.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    assert.match(
      output,
      new RegExp(PRIVATE_IMPORT_MESSAGE.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
    );
    assert.match(output, /complexity of 81/);
    assert.match(output, new RegExp(COMPLEXITY_CEILING_MESSAGE.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  });
});
