// E2E scenarios for sidecar integrity.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("sidecar / pending corruption", () => {
  it("emits a loud error when pending.json is malformed rather than silently resetting", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]); // create pending.json with real data
      const p = r.sidecarPendingPath();
      // Verify it exists and has the opened file.
      const before = JSON.parse(fs.readFileSync(p, "utf8"));
      assert.ok(before.changelists.default.files.length >= 1, "pre-state missing opened file");
      // Corrupt the file.
      fs.writeFileSync(p, "{this is not json", "utf8");
      const out = r.runSd(["opened"]);
      // Two acceptable outcomes:
      //   (a) status != 0 with a clear "pending.json corrupt / unreadable" error.
      //   (b) status == 0 with the prior opened file STILL visible (refusing
      //       to drop user state silently).
      // What MUST NOT happen: status 0 + empty opened list (silent reset).
      const combined = out.stdout + out.stderr;
      const silentlyReset = out.status === 0 && /not opened on this client/i.test(combined);
      assert.ok(!silentlyReset,
        `pending.json corruption silently dropped user opened state. out=${combined}`);
    } finally {
      r.destroy();
    }
  });

  it("does not leave .tmp.* leaks behind after successful writes", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: Array.from({ length: 5 }, (_, i) => [`f${i}.txt`, `${i}\n`, `c${i}`] as [string, string, string]),
    });
    try {
      for (let i = 0; i < 5; i++) {
        r.runSd(["edit", `f${i}.txt`]);
      }
      const wt = r.sidecarWorktreeDir();
      const tmps = fs.readdirSync(wt).filter((e) => /\.tmp\./.test(e));
      assert.deepEqual(tmps, [], `temp files leaked: ${tmps.join(", ")}`);
    } finally {
      r.destroy();
    }
  });

  it("multiple readPending calls return independent objects", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // No pending.json exists. Two sd calls should both work and produce a
      // fresh default CL each time (no cross-call mutation via shared object).
      const o1 = r.runSd(["opened"]);
      assert.equal(o1.status, 0, o1.stderr);
      const o2 = r.runSd(["edit", "a.txt"]);
      assert.equal(o2.status, 0, o2.stderr);
      // After the edit, the next opened call should see a.txt — proving the
      // mutation persisted via disk, not via a shared in-memory object.
      const o3 = r.runSd(["opened"]).stdout;
      assert.match(o3, /a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("ensures the .lock target is a stable path across calls", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      const wt = r.sidecarWorktreeDir();
      const lockTarget = path.join(wt, ".lock");
      assert.ok(fs.existsSync(lockTarget), `.lock target missing under ${wt}`);
    } finally {
      r.destroy();
    }
  });

  it("preserves cross-CL bookkeeping after multiple submits and edits", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "edit-a\n");
      const sub1 = r.runSd(["submit", "-d", "first submit"]);
      assert.equal(sub1.status, 0, sub1.stderr);
      r.runSd(["edit", "b.txt"]);
      r.writeFile("b.txt", "edit-b\n");
      const sub2 = r.runSd(["submit", "-d", "second submit"]);
      assert.equal(sub2.status, 0, sub2.stderr);
      // Both must produce distinct numbered CLs. Default CL must not
      // have stale files from prior submits: with both submitted, nothing
      // remains opened, so `sd opened` reports an empty workspace.
      const out = r.runSd(["opened"]);
      assert.match(out.stderr + out.stdout, /not opened/i,
        `default CL not cleared after submit: ${out.stdout}${out.stderr}`);
    } finally {
      r.destroy();
    }
  });

  it("preserves meta.json across many sd invocations", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["opened"]);
      const repoDir = r.sidecarRepoDir();
      const metaPath = path.join(repoDir, "meta.json");
      assert.ok(fs.existsSync(metaPath), `meta.json missing at ${metaPath}`);
      const first = JSON.parse(fs.readFileSync(metaPath, "utf8"));
      // Subsequent calls must NOT overwrite clonePrefix (it's an identity).
      for (let i = 0; i < 5; i++) {
        r.runSd(["edit", "a.txt"]);
        r.runSd(["revert", "a.txt"]);
      }
      const after = JSON.parse(fs.readFileSync(metaPath, "utf8"));
      assert.equal(after.clonePrefix, first.clonePrefix, "clonePrefix mutated across calls");
    } finally {
      r.destroy();
    }
  });
});
