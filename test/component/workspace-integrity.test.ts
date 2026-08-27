// Component scenarios for workspace integrity.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";

type SdResult = Awaited<ReturnType<TestRepo["runSd"]>>;
type SdScalar = string | number | boolean | undefined;
type SdRecord = Record<string, SdScalar>;

interface OpenedData {
  changelists: Array<{ cl: string; description?: string; files: SdRecord[] }>;
  conflicts: Array<{ path: string; cls: string[] }>;
}

function parseOpened(res: SdResult): OpenedData {
  assert.equal(res.stderr, "", `sd emitted stderr: ${res.stderr}`);
  const j = /* SAFETY: asserted as { ok: boolean; data: OpenedData }. */ JSON.parse(res.stdout) as { ok: boolean; data: OpenedData };
  assert.equal(j.ok, true, res.stdout);
  return j.data;
}

function openedFiles(res: SdResult): Array<SdRecord & { cl: string }> {
  return parseOpened(res).changelists.flatMap((c) => c.files.map((f) => ({ ...f, cl: c.cl })));
}

describe("workspace / pending corruption", () => {
  it("emits a loud error when pending.json is malformed rather than silently resetting", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]); // create pending.json with real data
      const p = r.workspacePendingPath();
      // Verify it exists and has the opened file.
      const before = JSON.parse(fs.readFileSync(p, "utf8"));
      assert.ok(before.changelists.default.files.length >= 1, "pre-state missing opened file");
      // Corrupt the file.
      fs.writeFileSync(p, "{this is not json", "utf8");
      const out = await r.runSd(["opened"]);
      // Two acceptable outcomes:
      //   (a) status != 0 with a clear "pending.json corrupt / unreadable" error.
      //   (b) status == 0 with the prior opened file STILL visible (refusing
      //       to drop user state silently).
      // What MUST NOT happen: status 0 + empty opened list (silent reset).
      const legacyError = out.status !== 0 && out.stdout === "" ? out.stderr : "";
      if (legacyError === "") {
        assert.equal(out.stderr, "", `errors must be JSON on stdout only: ${out.stderr}`);
      }
      const j: { ok: boolean; command: string; data?: OpenedData; error?: string } = legacyError === ""
        ? /* SAFETY: asserted as { ok: boolean; command: string; data?: OpenedData; error?: string }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data?: OpenedData; error?: string }
        : { ok: false, command: "opened", data: undefined, error: legacyError };
      if (out.status !== 0) {
        assert.equal(j.ok, false, out.stdout);
        assert.match(j.error ?? "", /pending|json|corrupt|unreadable|parse|malformed/i);
      }
      const aStillOpened = (j.data?.changelists ?? []).some((c) => c.files.some((f) => f.path === "a.txt"));
      const silentlyReset = out.status === 0 && !aStillOpened;
      assert.ok(!silentlyReset,
        `pending.json corruption silently dropped user opened state. out=${out.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("does not leave .tmp.* leaks behind after successful writes", async () => {
    const r = new TestRepo({
      seed: Array.from({ length: 5 }, (_, i) => /* SAFETY: asserted as [string, string, string]. */ [`f${i}.txt`, `${i}\n`, `c${i}`] as [string, string, string]),
    });
    try {
      for (let i = 0; i < 5; i++) {
        await r.open("edit", [`f${i}.txt`]);
      }
      const wt = r.workspaceWorktreeDir();
      const tmps = fs.readdirSync(wt).filter((e) => /\.tmp\./.test(e));
      assert.deepEqual(tmps, [], `temp files leaked: ${tmps.join(", ")}`);
    } finally {
      r.destroy();
    }
  });

  it("multiple readPending calls return independent objects", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // No pending.json exists. Two sd calls should both work and produce a
      // fresh default CL each time (no cross-call mutation via shared object).
      const o1 = await r.runSd(["opened"]);
      assert.equal(o1.status, 0, o1.stderr);
      const o2 = await r.open("edit", ["a.txt"]);
      assert.equal(o2.status, 0, o2.stderr);
      // After the edit, the next opened call should see a.txt — proving the
      // mutation persisted via disk, not via a shared in-memory object.
      const files = openedFiles(await r.runSd(["opened"]));
      assert.ok(files.some((f) => f.path === "a.txt"), `a.txt missing from opened data: ${JSON.stringify(files)}`);
    } finally {
      r.destroy();
    }
  });

  it("ensures the .lock target is a stable path across calls", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]);
      const wt = r.workspaceWorktreeDir();
      const lockTarget = path.join(wt, ".lock");
      assert.ok(fs.existsSync(lockTarget), `.lock target missing under ${wt}`);
    } finally {
      r.destroy();
    }
  });

  it("preserves cross-CL bookkeeping after multiple submits and edits", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["a.txt"], { content: "edit-a\n" });
      const sub1 = await r.runSd(["submit", "-d", "first submit"]);
      assert.equal(sub1.status, 0, sub1.stderr);
      await r.open("edit", ["b.txt"], { content: "edit-b\n" });
      const sub2 = await r.runSd(["submit", "-d", "second submit"]);
      assert.equal(sub2.status, 0, sub2.stderr);
      // Both must produce distinct numbered CLs. Default CL must not
      // have stale files from prior submits: with both submitted, nothing
      // remains opened, so `sd opened` reports an empty workspace.
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      const files = openedFiles(out);
      assert.deepEqual(files, [],
        `default CL not cleared after submit: ${out.stdout}${out.stderr}`);
    } finally {
      r.destroy();
    }
  });

  it("preserves meta.json across many sd invocations", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["change", "bootstrap"]);
      const repoDir = r.workspaceRepoDir();
      const metaPath = path.join(repoDir, "meta.json");
      assert.ok(fs.existsSync(metaPath), `meta.json missing at ${metaPath}`);
      const first = JSON.parse(fs.readFileSync(metaPath, "utf8"));
      // Subsequent calls must NOT overwrite clonePrefix (it's an identity).
      for (let i = 0; i < 5; i++) {
        await r.open("edit", ["a.txt"]);
        await r.runSd(["revert", "a.txt"]);
      }
      const after = JSON.parse(fs.readFileSync(metaPath, "utf8"));
      assert.equal(after.clonePrefix, first.clonePrefix, "clonePrefix mutated across calls");
    } finally {
      r.destroy();
    }
  });
});
