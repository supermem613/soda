import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { buildContext } from "../../src/context.js";
import { buildDpkDiffResultSet } from "../../src/diff/dpkTransform.js";
import { formatResult } from "../../src/formatters/index.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  additions?: number;
  deletions?: number;
  diff?: string;
}

describe("diff dpk content", () => {
  it("buildDpkDiffResultSet reconstructs unified diff content from orig/changed facets", async () => {
    const r = new TestRepo({ seed: [["a.txt", "line1\nline2\nline3\n", "init"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "line1\nCHANGED\nline3\n" });

      const packPath = path.join(r.cwd, "change.dpk");
      const pack = await r.runSd(["pack", "default", "-o", packPath]);
      assert.equal(pack.status, 0, pack.stderr || pack.stdout);

      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      const rs = await buildDpkDiffResultSet(ctx, packPath, true);
      const records = (JSON.parse(formatResult(rs)).data as DiffRecord[]);

      const file = records.find((rec) => rec.kind === "file" && rec.path === "a.txt");
      assert.ok(file, "a.txt file record present in DPK diff bundle");

      assert.ok(Number(file.additions) > 0, `expected additions>0, got ${file.additions}`);
      assert.ok(Number(file.deletions) > 0, `expected deletions>0, got ${file.deletions}`);
      assert.ok(typeof file.diff === "string" && file.diff.length > 0, "expected a non-empty reconstructed unified diff body");
      assert.ok((file.diff ?? "").includes("CHANGED"), "diff body should contain the new line content");
      assert.ok((file.diff ?? "").split("\n").some((l) => l.startsWith("-")), "diff body should contain a deletion line");
    } finally {
      r.destroy();
    }
  });
});
