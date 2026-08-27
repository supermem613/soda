// sd annotate <path> — structured per-line blame (the JSON substitute for
// `git blame`). One record per line carrying { line, sha, author, date }, and
// the `<path>@<rev>` form annotates the file as of that revision.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { isRuntimeNumber } from "../../src/domain/runtime-type.js";

function revParse(r: TestRepo, rev: string): string {
  const out = r.runGit(["rev-parse", rev]);
  assert.equal(out.status, 0, out.stderr);
  return out.stdout.trim();
}

interface AnnotateRecord {
  line?: number;
  sha?: string;
  author?: string;
  date?: string;
}

async function annotate(r: TestRepo, arg: string): Promise<AnnotateRecord[]> {
  const out = await r.runSdRaw(["annotate", arg]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: AnnotateRecord[] }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: AnnotateRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "annotate");
  return payload.data.filter((d) => isRuntimeNumber(d.line));
}

function byLine(records: AnnotateRecord[], line: number): AnnotateRecord {
  const rec = records.find((d) => d.line === line);
  assert.ok(rec, `record for line ${line} present`);
  return rec!;
}

describe("annotate / per-line blame", () => {
  it("attributes each line to the commit that last touched it", async () => {
    const r = new TestRepo({
      seed: [["a.txt", "line-one\nline-two\n", "c1"]],
    });
    try {
      r.writeFile("a.txt", "line-one\nline-two-edited\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "c2"]);
      const c1 = revParse(r, "HEAD~1");
      const c2 = revParse(r, "HEAD");

      const records = await annotate(r, "a.txt");
      assert.equal(records.length, 2, "one record per line");
      const l1 = byLine(records, 1);
      const l2 = byLine(records, 2);
      assert.equal(l1.sha, c1, "line 1 attributed to the first commit");
      assert.equal(l2.sha, c2, "line 2 attributed to the second commit");
      assert.ok((l1.author ?? "").length > 0, "author present");
      assert.ok((l1.date ?? "").length > 0, "date present");
    } finally {
      r.destroy();
    }
  });

  it("annotates the file as of a given revision with <path>@<rev>", async () => {
    const r = new TestRepo({
      seed: [["a.txt", "line-one\nline-two\n", "c1"]],
    });
    try {
      r.writeFile("a.txt", "line-one\nline-two-edited\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "c2"]);
      const c1 = revParse(r, "HEAD~1");

      const records = await annotate(r, "a.txt@HEAD~1");
      assert.equal(records.length, 2, "one record per line at the older revision");
      assert.equal(byLine(records, 1).sha, c1, "line 1 attributed to the first commit at HEAD~1");
      assert.equal(byLine(records, 2).sha, c1, "line 2 attributed to the first commit at HEAD~1 (before the edit)");
    } finally {
      r.destroy();
    }
  });
});
