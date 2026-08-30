import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { getRepositoryRoot } from "../support/repoRoot.js";

const LIVE_ROOT = getRepositoryRoot(import.meta.url);

function runOxlint(target: string) {
  // npm exec + shell on Windows paid ~1.5s extra per spawn vs node oxlint/bin.
  const oxlintBin = path.join(LIVE_ROOT, "node_modules", "oxlint", "bin", "oxlint");
  return spawnSync(process.execPath, [oxlintBin, "-c", "oxlint.config.ts", target], {
    cwd: LIVE_ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function outputOf(run: ReturnType<typeof runOxlint>): string {
  return `${run.stdout}\n${run.stderr}`;
}

const MOCK_CALL_ORDER_MESSAGE =
  "Do not assert mock call order or call counts. Assert observable behavior.";
const PRIVATE_IMPORT_MESSAGE =
  "Do not import private internals from tests. Use the public interface.";
const VACUOUS_THROWS_MESSAGE =
  "Do not call assert.throws with no expected error. Name the error, regex, or predicate.";
const COMPLEXITY_CEILING_MESSAGE = "Maximum allowed is 80";

describe("oxlint soda-anti-slop", () => {
  it("fails the no-mock-call-order bad fixture with the change-detector message", () => {
    const run = runOxlint("fixtures/soda-anti-slop/no-mock-call-order/bad.ts");
    const output = outputOf(run);
    assert.notEqual(run.status, 0, output);
    assert.match(output, new RegExp(escapeRegExp(MOCK_CALL_ORDER_MESSAGE)));
  });

  it("accepts the no-mock-call-order good fixture", () => {
    const run = runOxlint("fixtures/soda-anti-slop/no-mock-call-order/good.ts");
    assert.equal(run.status, 0, outputOf(run));
  });

  it("fails the no-private-test-import bad fixture with the change-detector message", () => {
    const run = runOxlint("fixtures/soda-anti-slop/no-private-test-import/bad.ts");
    const output = outputOf(run);
    assert.notEqual(run.status, 0, output);
    assert.match(output, new RegExp(escapeRegExp(PRIVATE_IMPORT_MESSAGE)));
  });

  it("accepts the no-private-test-import good fixture", () => {
    const run = runOxlint("fixtures/soda-anti-slop/no-private-test-import/good.ts");
    assert.equal(run.status, 0, outputOf(run));
  });

  it("fails the no-vacuous-throws bad fixture with the change-detector message", () => {
    const run = runOxlint("fixtures/soda-anti-slop/no-vacuous-throws/bad.ts");
    const output = outputOf(run);
    assert.notEqual(run.status, 0, output);
    assert.match(output, new RegExp(escapeRegExp(VACUOUS_THROWS_MESSAGE)));
  });

  it("accepts the no-vacuous-throws good fixture", () => {
    const run = runOxlint("fixtures/soda-anti-slop/no-vacuous-throws/good.ts");
    assert.equal(run.status, 0, outputOf(run));
  });

  it("fails the complexity fixture above the measured ceiling", () => {
    const run = runOxlint("fixtures/soda-anti-slop/complexity/bad.ts");
    const output = outputOf(run);
    assert.notEqual(run.status, 0, output);
    assert.match(output, /complexity of 81/);
    assert.match(output, new RegExp(escapeRegExp(COMPLEXITY_CEILING_MESSAGE)));
  });
});
