import assert from "node:assert/strict";
import test from "node:test";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { worktreeName } from "../../src/git/head.js";
import { writeMergeTransactionDirect } from "../../src/workspace/mergeTransaction.js";
import { TestRepo } from "./harness.js";

test("finalizes an unowned symlink entry without reading or writing its target", async (t) => {
  const repo = new TestRepo({ seed: [["target.txt", "target bytes\n", "seed"]] });
  t.after(() => repo.destroy());
  assert.equal((await repo.runSd(["init"])).status, 0);
  const before = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
  const blob = repo.runGit(["hash-object", "-w", "--stdin"], { input: "target.txt" }).stdout.trim();
  assert.equal(repo.runGit(["update-index", "--add", "--cacheinfo", `120000,${blob},link.txt`]).status, 0);
  const tree = repo.runGit(["write-tree"]).stdout.trim();
  const incoming = repo.runGit(["commit-tree", tree, "-p", before, "-m", "incoming link"]).stdout.trim();
  assert.equal(repo.runGit(["update-index", "--force-remove", "--", "link.txt"]).status, 0);
  fs.symlinkSync("target.txt", path.join(repo.cwd, "link.txt"));
  writeMergeTransactionDirect(repoWorkspaceDir(repo.cwd), worktreeName(repo.cwd), {
    version: 2, id: "symlink-merge", origin: "branch-divergence",
    currentCommit: before, incomingCommit: incoming, base: before,
    partialTree: tree, conflictPaths: [], targetRef: "refs/heads/main",
    createdAt: new Date().toISOString(),
  });
  const result = await repo.runSd(["continue"]);
  assert.equal(result.status, 0, result.stdout || result.stderr);
  const commit = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
  assert.equal(repo.runGit(["ls-tree", "HEAD", "--", "link.txt"]).stdout.trim(), `120000 blob ${blob}\tlink.txt`);
  assert.ok(repo.runGit(["ls-files", "--stage"]).stdout.trim().split(/\r?\n/).includes(`120000 ${blob} 0\tlink.txt`));
  assert.equal(repo.runGit(["rev-list", "--parents", "-n", "1", "HEAD"]).stdout.trim(), `${commit} ${before} ${incoming}`);
  assert.equal(fs.readlinkSync(path.join(repo.cwd, "link.txt")), "target.txt");
  assert.equal(repo.readFile("target.txt"), "target bytes\n");
});

test("retains the exact two-parent merge and split claims through metadata failure and retry", async (t) => {
  const repo = new TestRepo({
    seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "seed"], ["other.txt", "old\n", "seed"]],
  });
  try {
    await repo.runSd(["stream", "create", "incoming"]);
    await repo.open("edit", ["shared.txt"], { content: "1\n2\n3\nMERGED\n5\n6\n7\n" });
    assert.equal((await repo.runSd(["submit", "-d", "incoming edit"])).status, 0);
    const incoming = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
    await repo.runSd(["stream", "switch", "default"]);
    await repo.runSd(["stream", "create", "current"]);
    await repo.open("edit", ["other.txt"], { content: "current\n" });
    assert.equal((await repo.runSd(["submit", "-d", "current edit"])).status, 0);
    const before = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
    assert.equal((await repo.runSdRaw(["merge", "incoming"])).status, 0);
    const first = await repo.newCl("first");
    const second = await repo.newCl("second");
    const work = "1\nFIRST\n3\nMERGED\n5\nSECOND\n7\n";
    repo.writeFile("shared.txt", work);
    assert.equal((await repo.runSd(["chunk", "-c", first, "shared.txt:2-2"])).status, 0);
    assert.equal((await repo.runSd(["chunk", "-c", second, "shared.txt:6-6"])).status, 0);
    const checkpoint = repo.readPending().ownership?.["//depot/shared.txt"];
    const original = getHostFs().renameSync;
    let failed = false;
    t.mock.method(getHostFs(), "renameSync", (...args: Parameters<typeof original>) => {
      if (!failed && String(args[1]).endsWith("pending.json") &&
        repo.runGit(["rev-parse", "HEAD"]).stdout.trim() !== before) {
        failed = true;
        throw new Error("injected merge metadata failure");
      }
      return original(...args);
    });

    const initial = await repo.runSdRaw(["submit", "-d", "merge incoming"]);
    assert.equal(initial.status, 0, initial.stdout || initial.stderr);
    const commit = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
    const later = work.replace("SECOND", "SECOND-EDIT");
    repo.writeFile("shared.txt", later);
    const resumed = await repo.runSdRaw(["continue"]);
    assert.equal(resumed.status, 0, resumed.stdout || resumed.stderr);
    const pending = repo.readPending();
    assert.deepEqual({
      failed,
      committed: repo.runGit(["show", "HEAD:shared.txt"]).stdout,
      parents: repo.runGit(["rev-list", "--parents", "-n", "1", "HEAD"]).stdout.trim().split(" "),
      receipt: JSON.parse(resumed.stdout).data[0].commit,
      work: repo.readFile("shared.txt"),
      owners: [pending.changelists[first].files[0].depotPath, pending.changelists[second].files[0].depotPath],
      checkpoint: pending.ownership?.["//depot/shared.txt"],
    }, {
      failed: true,
      committed: "1\n2\n3\nMERGED\n5\n6\n7\n",
      parents: [commit, before, incoming],
      receipt: commit,
      work: later,
      owners: ["//depot/shared.txt", "//depot/shared.txt"],
      checkpoint,
    });
  } finally {
    repo.destroy();
  }
});
