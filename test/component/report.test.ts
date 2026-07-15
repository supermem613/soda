import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { TestRepo } from "./harness.js";

function parseCatalog(stdout: string): { commands?: unknown[] } {
  const parsed = JSON.parse(stdout) as { commands?: unknown[] };
  return parsed;
}

function isUnknownCommandEnvelope(result: { stdout: string; stderr: string }): boolean {
  try {
    const parsed = JSON.parse(result.stdout) as { ok?: boolean; error?: string; hint?: string };
    return parsed.ok === false && typeof parsed.error === "string" && /unknown command/i.test(parsed.error);
  } catch {
    return false;
  }
}

describe("report command surface", () => {
  it("registers report and report inspect in the schema", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const result = await repo.runSd(["schema", "report"]);
      assert.equal(result.status, 0, result.stderr || result.stdout);

      const catalog = parseCatalog(result.stdout);
      const specs = Array.isArray(catalog.commands) ? catalog.commands : [];
      assert.ok(Array.isArray(specs), `expected schema catalog array, got ${JSON.stringify(catalog)}`);

      const paths = specs.map((spec) => (spec as { path?: unknown }).path);
      assert.ok(
        paths.some((path) => Array.isArray(path) && path.length === 1 && path[0] === "report"),
        `missing report schema entry: ${JSON.stringify(paths)}`,
      );
      assert.ok(
        paths.some((path) => Array.isArray(path) && path.length === 2 && path[0] === "report" && path[1] === "inspect"),
        `missing report inspect schema entry: ${JSON.stringify(paths)}`,
      );
    } finally {
      repo.destroy();
    }
  });

  it("routes report as a known command", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const result = await repo.runSd(["report"]);
      assert.equal(result.status, 0, `expected report routing to succeed, got status ${result.status}: ${result.stdout}\n${result.stderr}`);
      assert.equal(
        isUnknownCommandEnvelope(result),
        false,
        `expected report routing to succeed, got unknown-command envelope: ${result.stdout}\n${result.stderr}`,
      );
    } finally {
      repo.destroy();
    }
  });
});
