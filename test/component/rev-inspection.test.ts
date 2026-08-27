// Rev-parse / ref inspection contract: the read-only surfaces that replace
// `git rev-parse`. `sd status data.summary` exposes the full head sha, the
// abbreviated branch ref, and the repo root, and `sd describe <rev>` resolves a
// symbolic revision (HEAD~1, branch, tag, short sha) to its full commit sha.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function revParse(r: TestRepo, rev: string): string {
  const out = r.runGit(["rev-parse", rev]);
  assert.equal(out.status, 0, out.stderr);
  return out.stdout.trim();
}

interface StatusSummary {
  head?: string;
  branch?: string;
  repoRoot?: string;
}

async function statusSummary(r: TestRepo): Promise<StatusSummary> {
  const out = await r.runSdRaw(["status"]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: { summary?: StatusSummary } }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: { summary?: StatusSummary } };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "status");
  assert.ok(payload.data.summary, "status data.summary present");
  return payload.data.summary!;
}

interface DescribeRecord {
  cl?: string;
  commit?: string;
  error?: string;
}

async function describeCommit(r: TestRepo, rev: string): Promise<string> {
  const out = await r.runSdRaw(["describe", rev]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: DescribeRecord[] }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: DescribeRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "describe");
  const rec = payload.data.find((d) => isRuntimeString(d.commit));
  assert.ok(rec, `describe ${rev} returned a commit record`);
  return rec!.commit!;
}

describe("rev-parse / ref inspection contract", () => {
  it("sd status data.summary exposes head (full sha), branch, and repoRoot", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "one\n", "first"],
        ["b.txt", "two\n", "second"],
      ],
    });
    try {
      const summary = await statusSummary(r);
      assert.equal(summary.head, revParse(r, "HEAD"), "summary.head is the full HEAD sha (git rev-parse HEAD)");
      const expectedBranch = r.runGit(["rev-parse", "--abbrev-ref", "HEAD"]).stdout.trim();
      assert.equal(summary.branch, expectedBranch, "summary.branch matches git rev-parse --abbrev-ref HEAD");
      // The harness copies a pre-initialized template git dir, so
      // `git rev-parse --show-toplevel` is unreliable here; assert against the
      // known repo root the harness created instead.
      assert.equal(
        path.resolve(summary.repoRoot ?? ""),
        path.resolve(r.cwd),
        `summary.repoRoot is the repo root [repoRoot=${JSON.stringify(summary.repoRoot)} cwd=${JSON.stringify(r.cwd)}]`,
      );
    } finally {
      r.destroy();
    }
  });

  it("sd describe resolves a symbolic revision to a full commit sha", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "one\n", "first"],
        ["b.txt", "two\n", "second"],
      ],
    });
    try {
      assert.equal(await describeCommit(r, "HEAD~1"), revParse(r, "HEAD~1"), "describe HEAD~1 returns the parent full sha");
      assert.equal(await describeCommit(r, "HEAD"), revParse(r, "HEAD"), "describe HEAD returns the tip full sha");
    } finally {
      r.destroy();
    }
  });
});
