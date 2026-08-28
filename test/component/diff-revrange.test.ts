// Two-/arbitrary-revision diff: `sd diff -i <A> -t <B>` renders the same
// structured per-file record as the opened-file and committed-change paths, for
// the delta between two commits, and honors a trailing pathspec filter.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  action?: string;
  additions?: number;
  deletions?: number;
  diff?: string;
}

async function diffData(r: TestRepo, args: string[]): Promise<DiffRecord[]> {
  const out = await r.runSdRaw(["diff", ...args]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: DiffRecord[] }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

function fileRecord(data: DiffRecord[], pathName: string): DiffRecord {
  const rec = data.find((d) => d.kind === "file" && d.path === pathName);
  assert.ok(rec, `file record for ${pathName} present`);
  return rec!;
}

function revParse(r: TestRepo, rev: string): string {
  const out = r.runGit(["rev-parse", rev]);
  assert.equal(out.status, 0, out.stderr);
  return out.stdout.trim();
}

function commitFile(r: TestRepo, rel: string, content: string, message: string): void {
  r.writeFile(rel, content);
  r.runGit(["add", rel]);
  r.runGit(["commit", "-qm", message]);
}

describe("diff / two-revision range", () => {
  it("returns structured per-file records for the delta between two commits", async () => {
    const r = new TestRepo({ seed: [["a.txt", "line1\nline2\n", "c1"]] });
    try {
      const from = revParse(r, "HEAD");
      commitFile(r, "a.txt", "line1\nline2-changed\n", "c2");
      commitFile(r, "b.txt", "new-b\n", "c3");
      const to = revParse(r, "HEAD");

      const data = await diffData(r, ["-i", from, "-t", to]);

      const a = fileRecord(data, "a.txt");
      assert.equal(a.action, "edit", "a.txt is an edit between the two revisions");
      assert.ok((a.additions ?? 0) >= 1, "a.txt records at least one addition");
      assert.ok((a.deletions ?? 0) >= 1, "a.txt records at least one deletion");
      assert.match(a.diff ?? "", /line2-changed/, "a.txt diff carries the changed hunk text");

      const b = fileRecord(data, "b.txt");
      assert.equal(b.action, "add", "b.txt is an add between the two revisions");
      assert.match(b.diff ?? "", /new-b/, "b.txt diff carries the added content");
    } finally {
      r.destroy();
    }
  });

  it("filters the range diff to a trailing pathspec", async () => {
    const r = new TestRepo({ seed: [["a.txt", "line1\n", "c1"]] });
    try {
      const from = revParse(r, "HEAD");
      commitFile(r, "a.txt", "line1\nline2\n", "c2");
      commitFile(r, "b.txt", "new-b\n", "c3");
      const to = revParse(r, "HEAD");

      const data = await diffData(r, ["-i", from, "-t", to, "a.txt"]);
      const files = data.filter((d) => d.kind === "file").map((d) => d.path);
      assert.deepEqual(files, ["a.txt"], "pathspec filters the range diff to a.txt only");
    } finally {
      r.destroy();
    }
  });
});
