import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { TestRepo } from "./harness.js";
import { captureOwnershipIndex } from "../../src/git/ownershipIndex.js";
import { getHostFs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { readArchive } from "../../src/pack/zip.js";

async function run(repo: TestRepo, args: string[]) {
  const result = await repo.runSd(args);
  if (result.status !== 0) {
    throw new Error(result.stderr || result.stdout);
  }
  return JSON.parse(result.stdout).data;
}

async function owners(repo: TestRepo) {
  const rows = await run(repo, ["chunks", "f.txt"]);
  return rows.map((row: { worktreeStart: number; cl: string }) => [row.worktreeStart, row.cl]);
}

describe("public prepared ownership consumption", () => {
  it("submits only A while retaining B, default work and unrelated staged content", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n6\n7\n", "seed"], ["other.txt", "old\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\nB\n3\nD\n5\nF\n7\n");
      await run(repo, ["chunk", "-c", a, "f.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "f.txt:4-4"]);
      repo.writeFile("other.txt", "staged\n");
      repo.runGit(["add", "other.txt"]);
      const stagedOid = repo.runGit(["hash-object", "other.txt"]).stdout.trim();
      await run(repo, ["submit", "-c", a]);
      assert.deepEqual([
        repo.runGit(["show", "HEAD:f.txt"]).stdout, repo.readBytes("f.txt").toString(),
        await owners(repo), captureOwnershipIndex(repo.cwd, ["other.txt"])["other.txt"],
      ], ["1\nB\n3\n4\n5\n6\n7\n", "1\nB\n3\nD\n5\nF\n7\n", [[4, b], [6, "default"]],
        [{ mode: "100644", oid: stagedOid, stage: 0 }]]);
    } finally {
      repo.destroy();
    }
  });

  it("transports duplicate sibling owners through a submitted earlier insertion", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "s\nb\nx\nb\ny\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      const c = await repo.newCl("C");
      repo.writeFile("f.txt", "q\ns\nB\nx\nB\ny\n");
      await run(repo, ["chunk", "-c", a, "f.txt:1-1"]);
      await run(repo, ["chunk", "-c", b, "f.txt:3-3"]);
      await run(repo, ["chunk", "-c", c, "f.txt:5-5"]);
      await run(repo, ["submit", "-c", a]);
      assert.deepEqual([repo.runGit(["show", "HEAD:f.txt"]).stdout, await owners(repo)],
        ["q\ns\nb\nx\nb\ny\n", [[3, b], [5, c]]]);
    } finally {
      repo.destroy();
    }
  });

  it("reverts only A and records the exact B/default survivor image", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n6\n7\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\nB\n3\nD\n5\nF\n7\n");
      await run(repo, ["chunk", "-c", a, "f.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "f.txt:4-4"]);
      await run(repo, ["revert", "-c", a, "f.txt"]);
      assert.deepEqual([repo.readBytes("f.txt").toString(), await owners(repo)],
        ["1\n2\n3\nD\n5\nF\n7\n", [[4, b], [6, "default"]]]);
    } finally {
      repo.destroy();
    }
  });

  it("retains the original ordered mixed-target revert identity after a write fault", async (t) => {
    const repo = new TestRepo({ seed: [["z.txt", "1\n2\n3\n4\n5\n", "seed"], ["a.txt", "old\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("z.txt", "1\nA\n3\nB\n5\n");
      await run(repo, ["chunk", "-c", a, "z.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "z.txt:4-4"]);
      await repo.open("edit", ["a.txt"], { cl: a, content: "A\n" });
      const original = getHostFs().writeFileSync;
      let failed = false;
      t.mock.method(getHostFs(), "writeFileSync", (...args: Parameters<typeof original>) => {
        if (String(args[0]) === repo.abs("z.txt") && !failed) {
          failed = true;
          throw new Error("injected destination failure");
        }
        return original(...args);
      });
      await repo.runSd(["revert", "-c", a, "z.txt", "a.txt"]);
      const recorded = repo.readPending().transition?.args;
      const reordered = await repo.runSd(["revert", "-c", a, "a.txt", "z.txt"]);
      assert.deepEqual(
        [recorded, reordered.status, JSON.parse(reordered.stdout).detail?.code],
        [["-c", a, "--", "z.txt", "a.txt"], 1, "OWNERSHIP_RECOVERY_REQUIRED"],
      );
      await run(repo, ["revert", "-c", a, "z.txt", "a.txt"]);
      assert.deepEqual([repo.readFile("z.txt"), repo.readFile("a.txt")], ["1\n2\n3\nB\n5\n", "old\n"]);
    } finally {
      repo.destroy();
    }
  });

  it("resumes the original scoped revert after a write fault without losing later work", async (t) => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\nA\n3\nB\n5\n");
      await run(repo, ["chunk", "-c", a, "f.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "f.txt:4-4"]);
      const original = getHostFs().writeFileSync;
      let failed = false;
      t.mock.method(getHostFs(), "writeFileSync", (...args: Parameters<typeof original>) => {
        const [file] = args;
        if (String(file) === repo.abs("f.txt") && !failed) {
          failed = true;
          throw new Error("injected destination failure");
        }
        return original(...args);
      });
      const first = await repo.runSd(["revert", "-c", a, "f.txt"]);
      repo.writeFile("later.txt", "later\n");
      const blocked = await repo.runSd(["add", "later.txt"]);
      const resumed = await repo.runSd(["revert", "-c", a, "f.txt"]);
      const added = await repo.runSd(["add", "later.txt"]);
      assert.deepEqual([
        first.status, JSON.parse(first.stdout).detail.code, blocked.status, resumed.status, added.status,
        repo.readFile("f.txt"), await owners(repo), repo.readFile("later.txt"),
      ], [1, "OWNERSHIP_RECOVERY_REQUIRED", 1, 0, 0, "1\n2\n3\nB\n5\n", [[4, b]], "later\n"]);
    } finally {
      repo.destroy();
    }
  });

  it("keeps the submitted base when surviving work is assigned whole and reverted", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\nA\n3\nB\n5\n");
      await run(repo, ["chunk", "-c", a, "f.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "f.txt:4-4"]);
      await run(repo, ["submit", "-c", a]);
      await run(repo, ["assign", "-c", b, "f.txt"]);
      await run(repo, ["revert", "-c", b, "f.txt"]);
      assert.deepEqual([repo.runGit(["show", "HEAD:f.txt"]).stdout, repo.readFile("f.txt")],
        ["1\nA\n3\n4\n5\n", "1\nA\n3\n4\n5\n"]);
    } finally {
      repo.destroy();
    }
  });

  it("saves a shared-file shelf while verifying the exact surviving B image", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\nA\n3\nB\n5\n");
      await run(repo, ["chunk", "-c", a, "f.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "f.txt:4-4"]);
      const saved = await repo.runSd(["shelf", "save", a]);
      assert.deepEqual([saved.status, repo.readFile("f.txt"), await owners(repo)],
        [0, "1\n2\n3\nB\n5\n", [[4, b]]]);
    } finally {
      repo.destroy();
    }
  });

  it("returns the same commit through finalization retry and the durable empty-CL receipt", async (t) => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      repo.writeFile("f.txt", "1\nA\n3\nB\n5\n");
      await run(repo, ["chunk", "-c", a, "f.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "f.txt:4-4"]);
      const original = getHostFs().renameSync;
      let failed = false;
      t.mock.method(getHostFs(), "renameSync", (...args: Parameters<typeof original>) => {
        const [from, to] = args;
        if (String(to).endsWith("pending.json") && !failed &&
          repo.readPending().transition !== undefined &&
          JSON.parse(getHostFs().readFileSync(from, "utf8")).transition === undefined) {
          failed = true;
          throw new Error("injected finalization failure");
        }
        return original(...args);
      });
      const first = await run(repo, ["submit", "-c", a]);
      const commit = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      repo.writeFile("f.txt", "1\nA\n3\nB2\n5\n");
      const resumed = await run(repo, ["submit", "-c", a]);
      const repeated = await run(repo, ["submit", "-c", a]);
      assert.deepEqual([
        failed, first[0].commit, resumed[0].commit, repeated[0].commit,
        repo.runGit(["rev-parse", "HEAD"]).stdout.trim(), repo.readFile("f.txt"), await owners(repo),
      ], [true, commit, commit, commit, commit, "1\nA\n3\nB2\n5\n", [[4, b]]]);
    } finally {
      repo.destroy();
    }
  });

  it("archives the retired checkpoint before explicit whole-file reassignment", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const a = await repo.newCl("A");
      const b = await repo.newCl("B");
      const c = await repo.newCl("C");
      const work = "1\nA\n3\nB\n5\n";
      repo.writeFile("f.txt", work);
      await run(repo, ["chunk", "-c", a, "f.txt:2-2"]);
      await run(repo, ["chunk", "-c", b, "f.txt:4-4"]);
      const result = await run(repo, ["assign", "-c", c, "f.txt"]);
      const archive = result[0].ownershipArchive ?? "";
      assert.match(archive, /^journal\/ownership-[0-9a-f]{64}\.dpk$/);
      const entries = await readArchive(path.resolve(repoWorkspaceDir(repo.cwd), archive));
      const archived = [...entries.values()].map((value) => value.toString("utf8")).join("\n");
      assert.deepEqual([
        archived.includes(Buffer.from(work).toString("base64")), archived.includes(a), archived.includes(b),
        repo.readFile("f.txt"), await owners(repo),
      ], [true, true, true, work, [[2, c], [4, c]]]);
    } finally {
      repo.destroy();
    }
  });
});
