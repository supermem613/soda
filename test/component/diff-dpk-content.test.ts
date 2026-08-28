import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { buildDpkDiffResultSet } from "../../src/diff/dpkTransform.js";
import { formatResult } from "../../src/formatters/index.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  readOnly?: boolean;
  additions?: number;
  deletions?: number;
  diff?: string;
}

describe("diff dpk content", () => {
  it("normalizes CRLF/LF end-of-line differences to the true minimal change", async () => {
    const r = new TestRepo({ seed: [["a.txt", "l1\nl2\nl3\nl4\nl5\nl6\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "l1\r\nl2\r\nCHANGED\r\nl4\r\nl5\r\nl6\r\n" });

      const packPath = path.join(r.cwd, "change.dpk");
      const pack = await r.runSd(["pack", "default", "-o", packPath]);
      assert.equal(pack.status, 0, pack.stderr || pack.stdout);

      const rs = await buildDpkDiffResultSet(r.cwd, packPath, true);
      const records = (/* SAFETY: asserted as DiffRecord[]. */ JSON.parse(formatResult(rs)).data as DiffRecord[]);

      const file = records.find((rec) => rec.kind === "file" && rec.path === "a.txt");
      assert.ok(file, "a.txt file record present in DPK diff bundle");

      const additions = Number(file.additions ?? 0);
      const deletions = Number(file.deletions ?? 0);
      const body = file.diff ?? "";
      assert.equal(additions, 1, `expected true minimal change additions=1, got additions=${additions} deletions=${deletions}`);
      assert.equal(deletions, 1, `expected true minimal change deletions=1, got additions=${additions} deletions=${deletions}`);
      assert.ok(body.includes("CHANGED"), "diff body should contain the new line content");
      assert.ok(additions + deletions < 6, `expected a small diff, got additions=${additions} deletions=${deletions} for a 6-line file`);
    } finally {
      r.destroy();
    }
  });

  it("buildDpkDiffResultSet reconstructs unified diff content from orig/changed facets", async () => {
    const r = new TestRepo({ seed: [["a.txt", "line1\nline2\nline3\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "line1\nCHANGED\nline3\n" });

      const packPath = path.join(r.cwd, "change.dpk");
      const pack = await r.runSd(["pack", "default", "-o", packPath]);
      assert.equal(pack.status, 0, pack.stderr || pack.stdout);

      const rs = await buildDpkDiffResultSet(r.cwd, packPath, true);
      const records = (/* SAFETY: asserted as DiffRecord[]. */ JSON.parse(formatResult(rs)).data as DiffRecord[]);

      const file = records.find((rec) => rec.kind === "file" && rec.path === "a.txt");
      assert.ok(file, "a.txt file record present in DPK diff bundle");

      assert.ok(Number(file.additions) > 0, `expected additions>0, got ${file.additions}`);
      assert.ok(Number(file.deletions) > 0, `expected deletions>0, got ${file.deletions}`);
      assert.ok(isRuntimeString(file.diff) && file.diff.length > 0, "expected a non-empty reconstructed unified diff body");
      assert.ok((file.diff ?? "").includes("CHANGED"), "diff body should contain the new line content");
      assert.ok((file.diff ?? "").split("\n").some((l) => l.startsWith("-")), "diff body should contain a deletion line");

      // The reconstructed viewer is offline and cannot write back, so the meta
      // and file records advertise readOnly so the viewer hides edit controls.
      const meta = records.find((rec) => rec.kind === "meta");
      assert.ok(meta, "meta record present in DPK diff bundle");
      assert.equal(meta.readOnly, true, "DPK meta record is marked read-only");
      assert.equal(file.readOnly, true, "DPK file record is marked read-only");
    } finally {
      r.destroy();
    }
  });

  it("sd diff -p reconstructs a pack from outside any soda repo", async () => {
    const r = new TestRepo({ seed: [["a.txt", "line1\nline2\nline3\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "line1\nCHANGED\nline3\n" });

      const packPath = path.join(r.cwd, "change.dpk");
      const pack = await r.runSd(["pack", "default", "-o", packPath]);
      assert.equal(pack.status, 0, pack.stderr || pack.stdout);

      // r.home is a bare temp dir with no soda workspace. A .dpk is a portable
      // artifact, so -p must reconstruct it without an initialized repo.
      const view = await r.runCliHarness(["diff", "-p", packPath], {
        cwd: r.home,
        skipJournalContract: true,
      });
      assert.equal(view.status, 0, `sd diff -p should succeed with no repo: ${view.stderr || view.stdout}`);
      const records = (/* SAFETY: asserted as DiffRecord[]. */ JSON.parse(view.stdout).data as DiffRecord[]);
      const file = records.find((rec) => rec.kind === "file" && rec.path === "a.txt");
      assert.ok(file, "a.txt file record reconstructed with no repo binding");
      assert.ok((file.diff ?? "").includes("CHANGED"), "reconstructed diff body contains the changed content");
    } finally {
      r.destroy();
    }
  });
});
