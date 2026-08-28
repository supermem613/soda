// Sparse sidequest lifecycle — memory-backed component spec.
//
// The real-git sparse-cone MECHANICS (out-of-cone tracked files staying
// skip-worktree, clean status, in-cone-only commits) are pinned by the
// production-backend contract in test/contracts/git/sparse-contract.test.ts.
// This spec exercises the `sd sidequest -z` PRODUCT lifecycle wrapped
// around those mechanics, and runs entirely in-process on MemoryPal so it does
// not spawn real `git`/`sd` subprocesses.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";

interface RunResult {
  status: number;
  stdout: string;
  stderr: string;
}

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sparse-sq-root-")));
}

function assertCleanSparseStatus(status: RunResult, label: string): void {
  assert.equal(status.status, 0, `${label} failed: ${status.stderr || status.stdout}`);
  const parsed = /* SAFETY: asserted as { data: { summary?: { clean?: boolean; deleted?: number; conflicts?: number }; files?: Array<{ path?: string }>; }; }. */ JSON.parse(status.stdout) as {
    data: {
      summary?: { clean?: boolean; deleted?: number; conflicts?: number };
      files?: Array<{ path?: string }>;
    };
  };
  assert.equal(parsed.data.summary?.clean, true, `expected clean sparse status but got: ${status.stdout}`);
  assert.equal(parsed.data.summary?.deleted, 0, `expected no deletions but got: ${status.stdout}`);
  assert.equal(parsed.data.summary?.conflicts, 0, `expected no conflicts but got: ${status.stdout}`);
  assert.ok(
    !(parsed.data.files ?? []).some((entry) => entry.path === "docs/skip.txt"),
    `expected no file entry for out-of-cone tracked file but got: ${status.stdout}`,
  );
}

function committedPaths(show: RunResult): string[] {
  assert.equal(show.status, 0, `git show failed: ${show.stderr || show.stdout}`);
  return show.stdout
    .split(/\r?\n/)
    .map((line) => /^[AMD]\t(.+)$/.exec(line.trim()))
    .filter((match): match is RegExpExecArray => match !== null)
    .map((match) => match[1]);
}

describe("sd sidequest — sparse lifecycle (memory)", () => {
  it("runs the sparse sidequest lifecycle in-process", async () => {
    const r = new TestRepo({
      seed: [
        ["src/keep.txt", "keep\n", "seed keep"],
        ["docs/skip.txt", "skip\n", "seed skip"],
      ],
    });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "sparse-lifecycle", "-r", root, "-z", "src", "-s", "off"]);
      assert.equal(start.status, 0, `sparse sidequest start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      assert.ok(sqPath, `sparse sidequest path missing: ${start.stdout}`);

      assert.equal(fs.existsSync(path.join(sqPath, "src", "keep.txt")), true, "requested sparse path is materialized");
      assert.equal(fs.existsSync(path.join(sqPath, "docs", "skip.txt")), false, "unrelated tracked directory remains out of cone");

      const listAfterStart = await r.runSd(["sidequest", "list"]);
      assert.equal(listAfterStart.status, 0, `sidequest list failed: ${listAfterStart.stderr || listAfterStart.stdout}`);
      const entriesAfterStart = (/* SAFETY: asserted as { data: Array<{ name?: string; state?: string }> }. */ JSON.parse(listAfterStart.stdout) as { data: Array<{ name?: string; state?: string }> }).data;
      const entry = entriesAfterStart.find((candidate) => candidate.name === "sparse-lifecycle");
      assert.ok(entry, "sparse sidequest is listed");
      assert.equal(entry!.state, "active", "sparse sidequest is listed as active");

      assertCleanSparseStatus(await r.runSdIn(sqPath, ["status"]), "initial sparse status");

      fs.writeFileSync(path.join(sqPath, "src", "keep.txt"), "keep from sparse sidequest\n", "utf8");

      const submit = await r.runSdIn(sqPath, ["submit", "-d", "sparse edit"]);
      assert.equal(submit.status, 0, `sd submit failed: ${submit.stderr || submit.stdout}`);

      const committed = committedPaths(r.runGitIn(sqPath, ["show", "--name-status", "HEAD"]));
      assert.deepEqual(committed, ["src/keep.txt"], "submitted commit should contain exactly the in-cone edit");

      assertCleanSparseStatus(await r.runSdIn(sqPath, ["status"]), "final sparse status");

      const invalid = await r.runSd(["sidequest", "start", "invalid-sparse-demo", "-r", root, "-z", "missing", "-s", "off"]);
      assert.notEqual(invalid.status, 0, "invalid sparse sidequest start should fail");
      const invalidMessage = (() => {
        try {
          return (/* SAFETY: asserted as { error?: string }. */ JSON.parse(invalid.stdout) as { error?: string }).error ?? "";
        } catch {
          return invalid.stderr || invalid.stdout;
        }
      })();
      assert.match(invalidMessage, /sparse path/i, "invalid sparse path should be rejected before sidequest creation");

      const list = await r.runSd(["sidequest", "list"]);
      assert.equal(list.status, 0, `sidequest list failed: ${list.stderr || list.stdout}`);
      const entries = (/* SAFETY: asserted as { data: Array<{ name?: string }> }. */ JSON.parse(list.stdout) as { data: Array<{ name?: string }> }).data;
      assert.equal(entries.some((candidate) => candidate.name === "invalid-sparse-demo"), false, "invalid sparse sidequest is not listed");
      assert.equal(fs.existsSync(path.join(root, "invalid-sparse-demo")), false, "invalid sparse sidequest directory is not created");
    } finally {
      await r.runSd(["sidequest", "abandon", "sparse-lifecycle", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
