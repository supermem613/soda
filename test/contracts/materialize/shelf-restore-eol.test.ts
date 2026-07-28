import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Runs only under the production PAL (real git). The memory PAL pins autocrlf
// off and cannot exercise git's EOL/clean-smudge filters, which is the whole
// point of this guard.

interface ShelfRow {
  id: string;
  sourceCl: string;
}

async function shelfIdForSource(r: RealSdRepo, sourceCl: string): Promise<string> {
  const listed = await r.runSd(["shelf", "list"]);
  assert.equal(listed.status, 0, listed.stderr || listed.stdout);
  const parsed = JSON.parse(listed.stdout) as { data: ShelfRow[] };
  const row = parsed.data.find((e) => e.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}: ${listed.stdout}`);
  return row.id;
}

describe("sd shelf restore under autocrlf", () => {
  it("restores onto a pristine worktree file whose checkout form differs from the committed blob", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      // autocrlf=true stores an LF blob while the correct working-tree form is
      // CRLF. The restore guard must compare the workspace against the checkout
      // form, not the raw blob, or every clean text file looks locally edited.
      r.commit("f.txt", "line1\r\nline2\r\n", "seed");

      const cl = "wip-1";
      const made = await r.runSd(["change", cl]);
      assert.equal(made.status, 0, `setup: sd change: ${made.stderr || made.stdout}`);
      r.writeFile("f.txt", "line1 changed\r\nline2\r\n");
      const opened = await r.runSd(["assign", "-c", cl, "f.txt"]);
      assert.equal(opened.status, 0, `setup: sd assign: ${opened.stderr || opened.stdout}`);

      const save = await r.runSd(["shelf", "save", cl]);
      assert.equal(save.status, 0, `setup: sd shelf save: ${save.stderr || save.stdout}`);
      const shelfId = await shelfIdForSource(r, cl);

      await r.runSd(["revert", "-c", cl, "f.txt"]);
      assert.equal(r.porcelain("f.txt"), "", "precondition: the worktree file is pristine before restore");

      const dst = "dst-1";
      const madeDst = await r.runSd(["change", dst]);
      assert.equal(madeDst.status, 0, `setup: sd change dst: ${madeDst.stderr || madeDst.stdout}`);
      const restore = await r.runSd(["shelf", "restore", shelfId, "-c", dst]);

      assert.equal(
        restore.status,
        0,
        `restore must not refuse a pristine worktree file: ${restore.stderr || restore.stdout}`,
      );
      assert.equal(
        r.readBytes("f.txt").toString("utf8"),
        "line1 changed\r\nline2\r\n",
        "restore must write the shelved content in the worktree's filter form",
      );
    } finally {
      r.destroy();
    }
  });
});
