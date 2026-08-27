import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

interface ShelfRow {
  id: string;
  sourceCl: string;
}

async function shelfIdForSource(repo: TestRepo, sourceCl: string): Promise<string> {
  const listed = await repo.runSdRaw(["shelf", "list"]);
  assert.equal(listed.status, 0, listed.stderr || listed.stdout);
  const parsed = /* SAFETY: asserted as { data: ShelfRow[] }. */ JSON.parse(listed.stdout) as { data: ShelfRow[] };
  const row = parsed.data.find((e) => e.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}: ${listed.stdout}`);
  return row.id;
}

describe("sd shelf restore under autocrlf", () => {
  it("restores onto a pristine worktree file whose checkout form differs from the committed blob", async () => {
    const repo = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      repo.writeFile("f.txt", "line1\r\nline2\r\n");
      const add = repo.runGit(["add", "f.txt"]);
      assert.equal(add.status, 0, `setup: git add: ${add.stderr || add.stdout}`);
      const commit = repo.runGit(["commit", "-qm", "seed"]);
      assert.equal(commit.status, 0, `setup: git commit: ${commit.stderr || commit.stdout}`);

      const cl = "wip-1";
      const made = await repo.runSdRaw(["change", cl]);
      assert.equal(made.status, 0, `setup: sd change: ${made.stderr || made.stdout}`);
      repo.writeFile("f.txt", "line1 changed\r\nline2\r\n");
      const opened = await repo.runSdRaw(["assign", "-c", cl, "f.txt"]);
      assert.equal(opened.status, 0, `setup: sd assign: ${opened.stderr || opened.stdout}`);

      const save = await repo.runSdRaw(["shelf", "save", cl]);
      assert.equal(save.status, 0, `setup: sd shelf save: ${save.stderr || save.stdout}`);
      const shelfId = await shelfIdForSource(repo, cl);
      assert.equal(
        repo.runGit(["status", "--porcelain", "--", "f.txt"]).stdout,
        "",
        "precondition: the worktree file is pristine before restore",
      );

      const dst = "dst-1";
      const madeDst = await repo.runSdRaw(["change", dst]);
      assert.equal(madeDst.status, 0, `setup: sd change dst: ${madeDst.stderr || madeDst.stdout}`);
      const restore = await repo.runSdRaw(["shelf", "restore", shelfId, "-c", dst]);
      assert.equal(
        restore.status,
        0,
        `restore must not refuse a pristine worktree file: ${restore.stderr || restore.stdout}`,
      );
      assert.equal(
        fs.readFileSync(repo.abs("f.txt")).toString("utf8"),
        "line1 changed\r\nline2\r\n",
        "restore must write the shelved content in the worktree's filter form",
      );
    } finally {
      // The component harness owns temp directories for each test. Leaving them
      // on disk is acceptable because they are isolated and short-lived.
    }
  });
});
