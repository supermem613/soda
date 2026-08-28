import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "../support/testRepo.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function parseData<T>(stdout: string): T {
  return (/* SAFETY: asserted as { data: T }. */ JSON.parse(stdout) as { data: T }).data;
}

function pathsFromRows(stdout: string): string[] {
  return parseData<Array<{ path?: string }>>(stdout)
    .map((row) => row.path)
    .filter((rowPath): rowPath is string => isRuntimeString(rowPath))
    .sort();
}

describe("path selectors for opened and tracked file sets", () => {
  it("scopes opened-file selectors to the invocation working directory", async () => {
    const repo = new TestRepo({
      seed: [
        ["root.txt", "root\n", "seed"],
        ["dir/a.txt", "a\n", "seed"],
        ["dir/sub/b.txt", "b\n", "seed"],
      ],
    });
    try {
      await repo.open("edit", ["root.txt"], { content: "ROOT\n" });
      await repo.open("edit", ["dir/a.txt"], { content: "A\n" });
      const nested = repo.abs("dir");

      const diff = await repo.runSdIn(nested, ["diff", "."]);
      assert.equal(diff.status, 0, diff.stdout || diff.stderr);
      assert.deepEqual([...new Set(pathsFromRows(diff.stdout).filter((p) => p.endsWith(".txt")))], ["dir/a.txt"]);

      const chunks = await repo.runSdIn(nested, ["chunks", "."]);
      assert.equal(chunks.status, 0, chunks.stdout || chunks.stderr);
      assert.deepEqual([...new Set(pathsFromRows(chunks.stdout))], ["dir/a.txt"]);
    } finally {
      repo.destroy();
    }
  });

  it("scopes tracked-file selectors to the invocation working directory", async () => {
    const repo = new TestRepo({
      seed: [
        ["root.txt", "root\n", "seed"],
        ["dir/a.txt", "a\n", "seed"],
        ["dir/sub/b.txt", "b\n", "seed"],
      ],
    });
    try {
      const nested = repo.abs("dir");

      const filesDot = await repo.runSdIn(nested, ["files", "."]);
      assert.equal(filesDot.status, 0, filesDot.stdout || filesDot.stderr);
      assert.deepEqual(pathsFromRows(filesDot.stdout), ["dir/a.txt", "dir/sub/b.txt"]);

      const filesEllipsis = await repo.runSdIn(nested, ["files", "..."]);
      assert.equal(filesEllipsis.status, 0, filesEllipsis.stdout || filesEllipsis.stderr);
      assert.deepEqual(pathsFromRows(filesEllipsis.stdout), ["dir/a.txt", "dir/sub/b.txt"]);

      const printed = await repo.runSdIn(nested, ["print", "-q", "..."]);
      assert.equal(printed.status, 0, printed.stdout || printed.stderr);
      assert.deepEqual(pathsFromRows(printed.stdout), ["dir/a.txt", "dir/sub/b.txt"]);

      const filelog = await repo.runSdIn(nested, ["filelog", "..."]);
      assert.equal(filelog.status, 0, filelog.stdout || filelog.stderr);
      const logged = parseData<{ files: Array<{ path: string }> }>(filelog.stdout).files.map((entry) => entry.path).sort();
      assert.deepEqual(logged, ["dir/a.txt", "dir/sub/b.txt"]);
    } finally {
      repo.destroy();
    }
  });

  it("supports explicit dir ellipsis and rewind previews", async () => {
    const repo = new TestRepo({
      seed: [
        ["root.txt", "root\n", "seed"],
        ["dir/a.txt", "a\n", "seed"],
        ["dir/sub/b.txt", "b\n", "seed"],
      ],
    });
    try {
      const listed = await repo.runSd(["files", "dir/..."]);
      assert.equal(listed.status, 0, listed.stdout || listed.stderr);
      assert.deepEqual(pathsFromRows(listed.stdout), ["dir/a.txt", "dir/sub/b.txt"]);

      const preview = await repo.runSd(["rewind", "-n", "dir/...@HEAD"]);
      assert.equal(preview.status, 0, preview.stdout || preview.stderr);
      assert.deepEqual(pathsFromRows(preview.stdout), ["dir/a.txt", "dir/sub/b.txt"]);
    } finally {
      repo.destroy();
    }
  });
});
