import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const data = json(res).data as unknown as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> };
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

describe("sd shelf restore", () => {
  it("restores a shelved edit into a target changelist", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);

      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);

      const dst = await r.newCl("dst");
      const u = await r.runSd(["shelf", "restore", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);

      assert.equal(r.readFile("a.txt"), "shelved\n");
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "a.txt" && f.action === "edit"), `expected shelf restore entry for a.txt, got ${JSON.stringify(files)}`);
      assert.deepEqual(json(u).data.map((row) => row.path), ["a.txt"]);
    } finally {
      r.destroy();
    }
  });

  it("refuses to overwrite a dirty workspace file and leaves the file in place", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);

      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);

      r.writeFile("a.txt", "local-edit\n");
      const dst = await r.newCl("dst");
      const u = await r.runSd(["shelf", "restore", src, "-c", dst]);
      assert.notEqual(u.status, 0, "shelf restore should refuse dirty workspace");
      assert.match(json(u).error ?? "", /differs from shelf|local edits|refusing/i);
      assert.equal(r.readFile("a.txt"), "local-edit\n");
    } finally {
      r.destroy();
    }
  });
});
