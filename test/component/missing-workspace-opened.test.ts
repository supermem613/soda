import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

function json(res: { stdout: string }): {
  ok: boolean;
  command: string;
  error?: string;
  hint?: string;
  data?: unknown;
} {
  return JSON.parse(res.stdout);
}

function openedPaths(res: { stdout: string }): string[] {
  const data = /* SAFETY: asserted as { changelists?: Array<{ files?: Array<{ path?: string }> }>; }. */ json(res).data as {
    changelists?: Array<{ files?: Array<{ path?: string }> }>;
  };
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => f.path ?? ""));
}

type DoctorRow = {
  name: string;
  ok: boolean;
  detail: string;
  path?: string;
  fixStatus?: string;
  action?: string;
  hint?: string;
};

function doctorRows(res: { stdout: string }, name: string): DoctorRow[] {
  const data = /* SAFETY: asserted as Array<JsonObject>. */ json(res).data as Array<JsonObject>;
  return /* SAFETY: asserted as DoctorRow[]. */ data.filter((row) => row.name === name) as DoctorRow[];
}

function poisonPending(
  r: TestRepo,
  entries: Array<{ rel: string; action: "add" | "edit"; haveRev?: string }>,
): void {
  const pending = r.readPending();
  const now = new Date().toISOString();
  for (const entry of entries) {
    pending.changelists.default.files.push({
      workspacePath: path.join(r.cwd, entry.rel),
      depotPath: `//depot/${entry.rel}`,
      action: entry.action,
      type: "text",
      haveRev: entry.haveRev ?? (entry.action === "add" ? "0" : "head"),
      openedAt: now,
    });
  }
  pending.changelists.default.updatedAt = now;
  r.writePendingRaw(`${JSON.stringify(pending, null, 2)}\n`);
}

describe("missing workspace opened files", () => {
  it("submit reports every missing add/edit path in one error", async () => {
    const r = new TestRepo({ seed: [["keep.txt", "keep\n", "base"]] });
    try {
      await r.newCl("bootstrap");
      poisonPending(r, [
        { rel: "ghost-a.txt", action: "add" },
        { rel: "ghost-b.txt", action: "add" },
        { rel: "keep.txt", action: "edit", haveRev: "head" },
      ]);
      // keep.txt is opened for edit but deleted from disk.
      fs.rmSync(path.join(r.cwd, "keep.txt"), { force: true });

      const submit = await r.runSd(["submit", "-d", "should fail all ghosts"]);
      assert.notEqual(submit.status, 0);
      const err = json(submit);
      assert.match(err.error ?? "", /opened file\(s\) missing from workspace:/);
      assert.match(err.error ?? "", /ghost-a\.txt/);
      assert.match(err.error ?? "", /ghost-b\.txt/);
      assert.match(err.error ?? "", /keep\.txt/);
      assert.match(err.hint ?? "", /doctor fix/);
    } finally {
      r.destroy();
    }
  });

  it("doctor fix drops ghost adds and restores missing edits from HEAD", async () => {
    const r = new TestRepo({
      seed: [["tracked.txt", "tracked-head\n", "base"]],
    });
    try {
      await r.newCl("bootstrap");

      // Three ghost shapes:
      // - add with no payload on disk -> drop
      // - edit present in HEAD but missing on disk -> restore HEAD bytes, keep open
      // - edit never present in HEAD -> drop (poisoned open)
      poisonPending(r, [
        { rel: "ghost-add.txt", action: "add" },
        { rel: "tracked.txt", action: "edit", haveRev: "head" },
        { rel: "never-in-head.txt", action: "edit", haveRev: "0" },
      ]);
      fs.rmSync(path.join(r.cwd, "tracked.txt"), { force: true });

      // Doctor emits one issue row per path (healthy checks emit nothing). Exit 1
      // when any issue row is present; the JSON envelope still has ok:true.
      const report = await r.runSd(["doctor"]);
      assert.equal(json(report).ok, true, report.stderr || report.stdout);
      assert.equal(report.status, 1, "doctor exits non-zero while ghosts remain");
      const missing = doctorRows(report, "missing-workspace-opened");
      assert.equal(missing.length, 3, report.stdout);
      assert.ok(missing.every((row) => row.ok === false));
      const missingPaths = missing.map((row) => row.path).sort();
      assert.deepEqual(missingPaths, ["ghost-add.txt", "never-in-head.txt", "tracked.txt"]);

      const fix = await r.runSd(["doctor", "fix"]);
      assert.equal(json(fix).ok, true, fix.stderr || fix.stdout);
      const fixed = doctorRows(fix, "missing-workspace-opened");
      assert.equal(fixed.length, 3, fix.stdout);
      assert.ok(fixed.every((row) => row.ok === true), fix.stdout);
      assert.equal(fixed.filter((row) => row.fixStatus === "removed").length, 2, fix.stdout);
      assert.equal(fixed.filter((row) => row.fixStatus === "restored").length, 1, fix.stdout);
      assert.equal(
        fixed.find((row) => row.path === "tracked.txt")?.fixStatus,
        "restored",
        fix.stdout,
      );

      assert.equal(
        fs.readFileSync(path.join(r.cwd, "tracked.txt"), "utf8"),
        "tracked-head\n",
      );

      const opened = openedPaths(await r.runSd(["opened"]));
      assert.ok(opened.includes("tracked.txt"), "restored edit stays opened");
      assert.ok(!opened.includes("ghost-add.txt"), "ghost add dropped");
      assert.ok(!opened.includes("never-in-head.txt"), "absent-head edit dropped");

      const submit = await r.runSd(["submit", "-d", "after heal"]);
      // tracked.txt remains an open edit matching HEAD. Submit must not fail
      // for missing workspace files whether it no-ops or lands a commit.
      if (submit.status !== 0) {
        assert.doesNotMatch(json(submit).error ?? "", /missing from workspace/);
      }

      const clean = await r.runSd(["doctor"]);
      assert.equal(
        doctorRows(clean, "missing-workspace-opened").length,
        0,
        clean.stdout,
      );
    } finally {
      r.destroy();
    }
  });
});
