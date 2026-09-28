import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

interface OpenedFile {
  path: string;
  action: "add" | "edit" | "delete";
}

interface OpenedChangelist {
  cl: string;
  files?: OpenedFile[];
}

interface OpenedEnvelope {
  data?: {
    changelists?: OpenedChangelist[];
  };
}

interface RangeEnvelope {
  data?: {
    mode?: string;
    base?: string;
    oldTip?: string;
    removedCommits?: number;
    previewBlockers?: Array<{
      kind?: string;
      path?: string;
    }>;
  };
}

interface RangeFixture {
  base: string;
  tip: string;
  files: string[];
  staleDeletePath: string | null;
  stagedPath: string | null;
}

interface PreviewSnapshot {
  refs: string;
  index: string;
  status: string;
  files: Record<string, string | null>;
  pending: string | null;
  state: string;
  streams: string;
  transaction: string | null;
}

function git(repo: TestRepo, args: string[]): string {
  const result = repo.runGit(args);
  assert.equal(result.status, 0, `${args.join(" ")} failed: ${result.stderr || result.stdout}`);
  return result.stdout.trim();
}

function indexBlob(repo: TestRepo, file: string): string {
  return git(repo, ["rev-parse", `:${file}`]);
}

async function sd(repo: TestRepo, args: string[]): Promise<{ stdout: string; stderr: string }> {
  const result = await repo.runSd(args);
  assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
  return result;
}

function openedFiles(stdout: string): Array<OpenedFile & { cl: string }> {
  const parsed = /* SAFETY: asserted as OpenedEnvelope. */ JSON.parse(stdout) as OpenedEnvelope;
  return (parsed.data?.changelists ?? []).flatMap((changelist) =>
    (changelist.files ?? []).map((file) => ({ ...file, cl: changelist.cl })),
  );
}

function openedChangelists(stdout: string): OpenedChangelist[] {
  const parsed = /* SAFETY: asserted as OpenedEnvelope. */ JSON.parse(stdout) as OpenedEnvelope;
  return parsed.data?.changelists ?? [];
}

function createOrigin(repo: TestRepo): string {
  const remoteRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-unsubmit-range-")));
  const remote = path.join(remoteRoot, "remote.git");
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
  git(repo, ["remote", "add", "origin", remote]);
  git(repo, ["push", "-q", "origin", "main"]);
  return remoteRoot;
}

async function bindOrigin(repo: TestRepo): Promise<string> {
  await sd(repo, ["stream", "bind", "origin/main"]);
  return git(repo, ["rev-parse", "refs/heads/main"]);
}

function commit(repo: TestRepo, message: string, changes: Array<[string, string | null]>): string {
  for (const [file, content] of changes) {
    if (content === null) {
      fs.rmSync(repo.abs(file), { force: true });
    } else {
      repo.writeFile(file, content);
    }
  }
  git(repo, ["add", "-A"]);
  git(repo, ["commit", "-qm", message]);
  return git(repo, ["rev-parse", "HEAD"]);
}

async function buildMergeRange(repo: TestRepo, empty = false, previewFixtures = false): Promise<RangeFixture> {
  const base = await bindOrigin(repo);
  repo.writeFile("side.txt", "side\n");
  git(repo, ["add", "side.txt"]);
  const sideTree = git(repo, ["write-tree"]);
  const sideTip = git(repo, ["commit-tree", sideTree, "-p", base, "-m", "side range commit"]);
  git(repo, ["reset", "--hard", base]);

  const staleDeletePath = previewFixtures ? "stale-delete.txt" : null;
  const stagedPath = previewFixtures ? "staged-only.txt" : null;
  const files = empty
    ? ["transient.txt"]
    : [
      "common.txt",
      "remove.txt",
      "main.txt",
      "side.txt",
      ...(staleDeletePath ? [staleDeletePath] : []),
      ...(stagedPath ? [stagedPath] : []),
    ];
  if (empty) {
    const baseTree = git(repo, ["rev-parse", `${base}^{tree}`]);
    const mergeTip = git(repo, ["commit-tree", baseTree, "-p", base, "-p", sideTip, "-m", "empty merge"]);
    git(repo, ["update-ref", "refs/heads/main", mergeTip, base]);
    git(repo, ["reset", "--hard", mergeTip]);
  } else {
    const staleDeleteChange: [string, string | null] | null = staleDeletePath
      ? [staleDeletePath, null]
      : null;
    const mainTip = commit(repo, "main range commit", [
      ["common.txt", "main change\n"],
      ["remove.txt", null],
      ["main.txt", "main\n"],
      ...(staleDeleteChange ? [staleDeleteChange] : []),
    ]);
    repo.writeFile("side.txt", "side\n");
    git(repo, ["add", "side.txt"]);
    const mergeTree = git(repo, ["write-tree"]);
    const mergeTip = git(repo, [
      "commit-tree",
      mergeTree,
      "-p",
      mainTip,
      "-p",
      sideTip,
      "-m",
      "merge range",
    ]);
    git(repo, ["update-ref", "refs/heads/main", mergeTip, mainTip]);
    git(repo, ["reset", "--hard", mergeTip]);
  }

  const tip = git(repo, ["rev-parse", "HEAD"]);
  const parents = git(repo, ["rev-list", "--parents", "-n", "1", tip]).split(/\s+/);
  assert.equal(parents.length, 3, "the range tip must be a two-parent merge commit");
  assert.equal(sideTip, parents[2]);
  await sd(repo, ["status"]);
  if (staleDeletePath) {
    assert.equal(repo.exists(staleDeletePath), false);
    assert.equal(git(repo, ["ls-tree", "-r", "--name-only", "HEAD", "--", staleDeletePath]), "");
  }
  return { base, tip, files, staleDeletePath, stagedPath };
}

function snapshot(repo: TestRepo, files: string[]): PreviewSnapshot {
  const worktree: Record<string, string | null> = {};
  for (const file of files) {
    worktree[file] = repo.exists(file) ? repo.readFile(file) : null;
  }
  const transactionPath = path.join(repo.workspaceWorktreeDir(), "unsubmit-transaction.json");
  return {
    refs: [
      `HEAD=${git(repo, ["rev-parse", "HEAD"])}`,
      `refs/heads/main=${git(repo, ["rev-parse", "refs/heads/main"])}`,
    ].join("\n"),
    index: git(repo, ["write-tree"]),
    status: git(repo, ["status", "--porcelain"]),
    files: worktree,
    pending: fs.existsSync(repo.workspacePendingPath())
      ? fs.readFileSync(repo.workspacePendingPath(), "utf8")
      : null,
    state: fs.readFileSync(repo.workspaceStatePath(), "utf8"),
    streams: fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8"),
    transaction: fs.existsSync(transactionPath) ? fs.readFileSync(transactionPath, "utf8") : null,
  };
}

describe("sd unsubmit -a", () => {
  it("unsubmits local commits from the merge base when the authoritative upstream has advanced", async () => {
    const repo = new TestRepo({ seed: [["base.txt", "base\n", "base"]] });
    const remoteRoot = createOrigin(repo);
    try {
      const base = await bindOrigin(repo);
      commit(repo, "local one", [["one.txt", "one\n"]]);
      const localTip = commit(repo, "local two", [["two.txt", "two\n"]]);
      const baseTree = git(repo, ["rev-parse", `${base}^{tree}`]);
      const remoteTip = git(repo, ["commit-tree", baseTree, "-p", base, "-m", "remote advance"]);
      git(repo, ["push", "-q", "origin", `${remoteTip}:refs/heads/main`]);
      await sd(repo, ["status"]);

      const result = await repo.runSd(["unsubmit", "-a"]);
      assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
      const parsed = /* SAFETY: asserted as RangeEnvelope. */ JSON.parse(result.stdout) as RangeEnvelope;
      assert.equal(parsed.data?.base, base);
      assert.equal(parsed.data?.removedCommits, 2);
      assert.equal(git(repo, ["rev-parse", "HEAD"]), base);
      assert.equal(git(repo, ["rev-parse", "refs/heads/main"]), base);
      assert.equal(git(repo, ["rev-parse", "refs/remotes/origin/main"]), remoteTip);
      assert.notEqual(localTip, remoteTip);
      assert.deepEqual(
        openedFiles((await sd(repo, ["opened"])).stdout)
          .map((file) => ({ path: file.path, action: file.action }))
          .sort((left, right) => left.path.localeCompare(right.path)),
        [
          { path: "one.txt", action: "add" },
          { path: "two.txt", action: "add" },
        ],
      );
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("does not warn about missing undo evidence for its intentional recovery transaction", async () => {
    const repo = new TestRepo({ seed: [["base.txt", "base\n", "base"]] });
    const remoteRoot = createOrigin(repo);
    try {
      await bindOrigin(repo);
      commit(repo, "local one", [["one.txt", "one\n"]]);

      const result = await repo.runSd(["unsubmit", "-a", "-n"]);
      assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
      assert.doesNotMatch(result.stderr, /undo forensic evidence/);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("unsubmits the full unpublished merge-containing range to the authoritative base", async () => {
    const repo = new TestRepo({
      seed: [
        ["common.txt", "base\n", "base common"],
        ["remove.txt", "remove\n", "base removal"],
      ],
    });
    const remoteRoot = createOrigin(repo);
    try {
      const range = await buildMergeRange(repo);
      const result = await repo.runSd(["unsubmit", "-a"]);
      assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
      assert.equal(git(repo, ["rev-parse", "HEAD"]), range.base);
      assert.equal(git(repo, ["rev-parse", "refs/heads/main"]), range.base);

      const opened = openedFiles((await sd(repo, ["opened"])).stdout)
        .map((file) => ({ cl: file.cl, path: file.path, action: file.action }))
        .sort((left, right) => left.path.localeCompare(right.path));
      assert.equal(new Set(opened.map((file) => file.cl)).size, 1);
      assert.notEqual(opened[0]?.cl, "default");
      assert.deepEqual(opened, [
        { cl: opened[0]?.cl, path: "common.txt", action: "edit" },
        { cl: opened[0]?.cl, path: "main.txt", action: "add" },
        { cl: opened[0]?.cl, path: "remove.txt", action: "delete" },
        { cl: opened[0]?.cl, path: "side.txt", action: "add" },
      ]);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("does not create a changelist when the aggregate range delta is empty", async () => {
    const repo = new TestRepo({ seed: [["base.txt", "base\n", "base"]] });
    const remoteRoot = createOrigin(repo);
    try {
      const range = await buildMergeRange(repo, true);
      const result = await repo.runSd(["unsubmit", "-a"]);
      assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
      assert.equal(git(repo, ["rev-parse", "HEAD"]), range.base);
      assert.deepEqual(openedChangelists((await sd(repo, ["opened"])).stdout), []);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("refuses a range when an interior removed commit is reachable from a remote-tracking ref", async () => {
    const repo = new TestRepo({ seed: [["base.txt", "base\n", "base"]] });
    const remoteRoot = createOrigin(repo);
    try {
      await bindOrigin(repo);
      commit(repo, "range one", [["one.txt", "one\n"]]);
      const interior = commit(repo, "range two", [["two.txt", "two\n"]]);
      const tip = commit(repo, "range three", [["three.txt", "three\n"]]);
      git(repo, ["update-ref", "refs/remotes/origin/review", interior]);
      await sd(repo, ["status"]);

      const result = await repo.runSd(["unsubmit", "-a"]);
      assert.notEqual(result.status, 0);
      assert.match(`${result.stdout}\n${result.stderr}`, /published|reachable/i);
      assert.match(`${result.stdout}\n${result.stderr}`, /origin\/review/i);
      assert.equal(git(repo, ["rev-parse", "HEAD"]), tip);
      assert.equal(git(repo, ["rev-parse", "refs/heads/main"]), tip);
      assert.deepEqual(openedChangelists((await sd(repo, ["opened"])).stdout), []);
      assert.equal(fs.existsSync(path.join(repo.workspaceWorktreeDir(), "unsubmit-transaction.json")), false);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("preview leaves refs, index, worktree, pending state, and transaction state unchanged", async () => {
    const repo = new TestRepo({
      seed: [
        ["common.txt", "base\n", "base common"],
        ["remove.txt", "remove\n", "base removal"],
      ],
    });
    const remoteRoot = createOrigin(repo);
    try {
      const range = await buildMergeRange(repo);
      const before = snapshot(repo, range.files);
      const result = await repo.runSd(["unsubmit", "-a", "-n"]);
      assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
      assert.deepEqual(snapshot(repo, range.files), before);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("previews a range with orphaned staged content and reports blockers without mutation", async () => {
    const repo = new TestRepo({
      seed: [
        ["common.txt", "base\n", "base common"],
        ["remove.txt", "remove\n", "base removal"],
        ["stale-delete.txt", "stale\n", "base stale delete"],
      ],
    });
    const remoteRoot = createOrigin(repo);
    try {
      const range = await buildMergeRange(repo, false, true);
      assert.ok(range.staleDeletePath);
      assert.ok(range.stagedPath);
      repo.writeFile(range.stagedPath, "index only\n");
      git(repo, ["add", "--", range.stagedPath]);
      fs.rmSync(repo.abs(range.stagedPath), { force: true });
      const stagedBlob = indexBlob(repo, range.stagedPath);

      const before = snapshot(repo, range.files);
      const preview = await repo.runSd(["unsubmit", "-a", "-n"]);
      assert.equal(preview.status, 0, `${preview.stdout}\n${preview.stderr}`);
      const parsed = /* SAFETY: asserted as RangeEnvelope. */ JSON.parse(preview.stdout) as RangeEnvelope;
      assert.equal(parsed.data?.mode, "range");
      assert.equal(parsed.data?.base, range.base);
      assert.equal(parsed.data?.oldTip, range.tip);
      assert.ok((parsed.data?.removedCommits ?? 0) > 0);
      const blockers = parsed.data?.previewBlockers;
      assert.ok(Array.isArray(blockers));
      const stagedBlocker = blockers.find((blocker) => blocker.path === range.stagedPath);
      assert.ok(stagedBlocker);
      assert.equal(stagedBlocker.kind, "staged-index");
      assert.deepEqual(snapshot(repo, range.files), before);

      const actual = await repo.runSd(["unsubmit", "-a"]);
      assert.notEqual(actual.status, 0);
      assert.match(`${actual.stdout}\n${actual.stderr}`, /staged index changes block unsubmit\./);
      assert.equal(indexBlob(repo, range.stagedPath), stagedBlob);
      assert.deepEqual(snapshot(repo, range.files), before);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("rejects preview mode without range mode without changing repository or Soda state", async () => {
    const repo = new TestRepo({
      seed: [
        ["common.txt", "base\n", "base common"],
        ["remove.txt", "remove\n", "base removal"],
      ],
    });
    const remoteRoot = createOrigin(repo);
    try {
      const range = await buildMergeRange(repo);
      const before = snapshot(repo, range.files);
      const result = await repo.runSd(["unsubmit", "-n"]);
      assert.notEqual(result.status, 0);
      assert.match(`${result.stdout}\n${result.stderr}`, /-n requires -a/);
      assert.deepEqual(snapshot(repo, range.files), before);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });

  it("plain sd unsubmit still refuses a merge tip", async () => {
    const repo = new TestRepo({
      seed: [
        ["common.txt", "base\n", "base common"],
        ["remove.txt", "remove\n", "base removal"],
      ],
    });
    const remoteRoot = createOrigin(repo);
    try {
      const range = await buildMergeRange(repo);
      const result = await repo.runSd(["unsubmit"]);
      assert.notEqual(result.status, 0);
      assert.match(`${result.stdout}\n${result.stderr}`, /merge commit/i);
      assert.equal(git(repo, ["rev-parse", "HEAD"]), range.tip);
      assert.deepEqual(openedChangelists((await sd(repo, ["opened"])).stdout), []);
    } finally {
      repo.destroy();
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });
});
