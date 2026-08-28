// Regression guard for shelf-restore have-rev handling. Shelf restore must carry
// the real HEAD have-revision onto each restored entry so a later revert can
// rebuild HEAD content. When restore stamps haveRev "0", revert of a restored
// edit whose workspace differs from HEAD, or of a restored delete, is refused.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; data: JsonRecord[]; error?: string } {
  return JSON.parse(res.stdout);
}

async function idForSource(r: TestRepo, sourceCl: string): Promise<string> {
  const listed = json(await r.runSd(["shelf", "list"]));
  const row = listed.data.find((e) => e.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}: ${JSON.stringify(listed.data)}`);
  return /* SAFETY: asserted as string. */ row.id as string;
}

describe("sd shelf restore preserves have-rev", () => {
  it("lets a restored edit be reverted back to HEAD content", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "seed a"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);

      await r.runSd(["revert", "-c", src, "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);

      const dst = await r.newCl("dst");
      const restore = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(restore.status, 0, restore.stderr);
      assert.equal(r.readFile("a.txt"), "shelved\n");

      const rev = await r.runSd(["revert", "-c", dst, "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.readFile("a.txt"), "base\n", "revert must restore HEAD content");
    } finally {
      r.destroy();
    }
  });

  it("lets a restored delete be reverted back to HEAD content", async () => {
    const r = new TestRepo({ seed: [["b.txt", "keep\n", "seed b"]] });
    try {
      const src = await r.newCl("srcdel");
      await r.open("delete", ["b.txt"], { cl: src });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);

      await r.runSd(["revert", "-c", src, "b.txt"]);

      const dst = await r.newCl("dstdel");
      const restore = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(restore.status, 0, restore.stderr);

      // Reverting the restored delete must clear the delete and leave HEAD
      // content in place. That requires the recorded have-revision; with
      // haveRev "0" revert refuses and the file stays opened for delete.
      const rev = await r.runSd(["revert", "-c", dst, "b.txt"]);
      assert.equal(rev.status, 0, rev.stderr);

      const after = /* SAFETY: asserted as { data: { files: Array<{ path: string; action: string }> }; }. */ JSON.parse((await r.runSd(["status"])).stdout) as {
        data: { files: Array<{ path: string; action: string }> };
      };
      const stillOpenForDelete = after.data.files.some(
        (f) => f.path === "b.txt" && f.action === "delete",
      );
      assert.equal(stillOpenForDelete, false, "revert must clear the restored delete");
      assert.equal(r.exists("b.txt"), true, "revert must leave the file at HEAD");
      assert.equal(r.readFile("b.txt"), "keep\n", "revert must restore deleted file to HEAD content");
    } finally {
      r.destroy();
    }
  });

  it("treats a restored edit as an add when the path is absent from current HEAD", async () => {
    const r = new TestRepo({ seed: [["removed.txt", "base\n", "seed removed"]] });
    try {
      const src = await r.newCl("src-removed");
      await r.open("edit", ["removed.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const shelfId = await idForSource(r, src);

      r.runGit(["rm", "removed.txt"]);
      r.runGit(["commit", "-qm", "remove file before shelf restore"]);

      const dst = await r.newCl("dst-removed");
      const restore = await r.runSd(["shelf", "restore", shelfId, "-c", dst]);
      assert.equal(restore.status, 0, restore.stderr);
      assert.equal(r.readFile("removed.txt"), "shelved\n");
      const restored = /* SAFETY: asserted as { data: { files: Array<{ path: string; action: string }> }; }. */ JSON.parse((await r.runSd(["status"])).stdout) as {
        data: { files: Array<{ path: string; action: string }> };
      };
      const restoredEntry = restored.data.files.find((f) => f.path === "removed.txt");

      const rev = await r.runSd(["revert", "-c", dst, "removed.txt"]);
      assert.equal(rev.status, 0, `revert failed: ${rev.stdout}\n${rev.stderr}`);
      assert.equal(restoredEntry?.action, "add", "restore must classify the path against current HEAD");
      assert.equal(r.exists("removed.txt"), false, "revert must restore the current HEAD state");

      const after = /* SAFETY: asserted as { data: { files: Array<{ path: string; action: string }> }; }. */ JSON.parse((await r.runSd(["status"])).stdout) as {
        data: { files: Array<{ path: string; action: string }> };
      };
      assert.equal(
        after.data.files.some((f) => f.path === "removed.txt"),
        false,
        "revert must clear the restored path from pending state",
      );
    } finally {
      r.destroy();
    }
  });
});
