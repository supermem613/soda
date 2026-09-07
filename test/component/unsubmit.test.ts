import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { writeCarryJournal } from "../../src/workspace/carryJournal.js";
import { barrierPath, barrierReachedPath } from "../../src/workspace/testBarrier.js";
import { TestRepo } from "./harness.js";
import { statusRecordsWithoutPhantoms } from "../../src/reconcile/phantomHeal.js";
import {
  worktreePathExistsExact,
  worktreePathsReferToSameEntry,
} from "../../src/commands/unsubmit.js";

interface UnsubmitData {
  operationId: string;
  oldTip: string;
  newTip: string;
  parent: string;
  changelist: string;
  recoveryRef: string;
  reopened: {
    add: number;
    edit: number;
    delete: number;
    total: number;
  };
}

interface UnsubmitEnvelope {
  ok: boolean;
  command: string;
  data?: UnsubmitData;
  error?: string;
  hint?: string;
}

interface OpenedFile {
  path: string;
  action: "add" | "edit" | "delete";
}

const sourceRoot = fs.existsSync(path.join(process.cwd(), "README.md"))
  ? process.cwd()
  : path.resolve(process.cwd(), "..", "..");

function envelope(stdout: string): UnsubmitEnvelope {
  return /* SAFETY: asserted as the public soda envelope used by these tests. */ JSON.parse(stdout) as UnsubmitEnvelope;
}

function openedFiles(stdout: string): Array<OpenedFile & { cl: string }> {
  const parsed = /* SAFETY: asserted as the public opened output projection used below. */ JSON.parse(stdout) as {
    data: { changelists?: Array<{ cl: string; files?: OpenedFile[] }> };
  };
  return (parsed.data.changelists ?? []).flatMap((changelist) =>
    (changelist.files ?? []).map((file) => ({ ...file, cl: changelist.cl })),
  );
}

async function submitEdit(repo: TestRepo, content = "tip\n"): Promise<{ oldTip: string; parent: string }> {
  await repo.open("edit", ["a.txt"], { content });
  const submit = await repo.runSd(["submit", "-d", "tip"]);
  assert.equal(submit.status, 0, submit.stderr || submit.stdout);
  return {
    oldTip: repo.runGit(["rev-parse", "HEAD"]).stdout.trim(),
    parent: repo.runGit(["rev-parse", "HEAD^"]).stdout.trim(),
  };
}

function withOrigin(repo: TestRepo): string {
  const remote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-unsubmit-remote-"))) + path.sep + "remote.git";
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
  assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
  const pushed = repo.runGit(["push", "-q", "origin", "main"]);
  assert.equal(pushed.status, 0, pushed.stderr || pushed.stdout);
  return remote;
}

async function waitForFile(filePath: string): Promise<void> {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    if (fs.existsSync(filePath)) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error(`timed out waiting for ${filePath}`);
}

function corruptIndexOnly(repo: TestRepo, pathName = "a.txt"): void {
  const original = repo.readFile(pathName);
  repo.writeFile(pathName, "foreign index content\n");
  assert.equal(repo.runGit(["add", pathName]).status, 0);
  repo.writeFile(pathName, original);
}

describe("sd unsubmit", () => {
  it("ignores only proven phantom-dirty worktree entries", () => {
    const status = [
      " M common/git-hooks/pre-commit",
      "MM common/git-hooks/staged-and-unstaged",
      " M src/real-edit.ts",
      "M  src/staged.ts",
      "?? src/untracked.ts",
      "",
    ].join("\0");

    assert.deepEqual(
      statusRecordsWithoutPhantoms("unused", status, ["common/git-hooks/pre-commit"]),
      ["MM common/git-hooks/staged-and-unstaged", " M src/real-edit.ts", "M  src/staged.ts", "?? src/untracked.ts"],
    );
  });

  it("distinguishes exact path casing on case-insensitive worktrees", () => {
    const r = new TestRepo({ seed: [["CaseDir/README.md", "upper\n", "c1"]] });
    try {
      assert.equal(worktreePathExistsExact(r.cwd, "CaseDir/README.md"), true);
      assert.equal(worktreePathExistsExact(r.cwd, "CaseDir/readme.md"), false);
      assert.equal(worktreePathExistsExact(r.cwd, "casedir/README.md"), false);
    } finally {
      r.destroy();
    }
  });

  it("accepts case aliases only when both spellings resolve to the same filesystem entry", () => {
    const r = new TestRepo({ seed: [["CaseDir/README.md", "upper\n", "c1"]] });
    try {
      const lowercasePath = path.join(r.cwd, "CaseDir", "readme.md");
      const filesystemResolvesAlias = fs.existsSync(lowercasePath);
      assert.equal(
        worktreePathsReferToSameEntry(r.cwd, "CaseDir/README.md", "CaseDir/readme.md"),
        filesystemResolvesAlias,
      );

      if (!filesystemResolvesAlias) {
        fs.linkSync(path.join(r.cwd, "CaseDir", "README.md"), lowercasePath);
        assert.equal(worktreePathsReferToSameEntry(r.cwd, "CaseDir/README.md", "CaseDir/readme.md"), false);
      }
    } finally {
      r.destroy();
    }
  });

  it("treats a non-directory exact-path prefix as absent instead of throwing", () => {
    const r = new TestRepo({ seed: [["blocked", "file\n", "c1"]] });
    try {
      assert.equal(worktreePathExistsExact(r.cwd, "blocked/child.txt"), false);
    } finally {
      r.destroy();
    }
  });

  it("moves an attached branch to HEAD's parent and reopens the exact tip delta in one fresh changelist", async () => {
    const r = new TestRepo({
      seed: [
        ["edit.txt", "before\n", "seed edit"],
        ["delete.txt", "remove me\n", "seed delete"],
      ],
    });
    try {
      await r.open("edit", ["edit.txt"], { content: "after\n" });
      r.writeBytes("add.txt", Buffer.from([0x61, 0x64, 0x64, 0x00, 0xff]));
      await r.open("delete", ["delete.txt"]);
      const submit = await r.runSd(["submit", "-d", "tip"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const oldTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parent = r.runGit(["rev-parse", "HEAD^"]).stdout.trim();

      const out = await r.runSd(["unsubmit"]);
      assert.equal(out.status, 0, `${out.stdout}\n${out.stderr}`);
      const parsed = /* SAFETY: the successful unsubmit envelope has data. */ envelope(out.stdout) as UnsubmitEnvelope & { data: UnsubmitData };

      assert.equal(parsed.command, "unsubmit");
      assert.deepEqual({
        oldTip: parsed.data.oldTip,
        newTip: parsed.data.newTip,
        parent: parsed.data.parent,
        changelist: parsed.data.changelist,
        reopened: parsed.data.reopened,
      }, {
        oldTip,
        newTip: parent,
        parent,
        changelist: parsed.data.changelist,
        reopened: { add: 1, edit: 1, delete: 1, total: 3 },
      });
      assert.notEqual(parsed.data.changelist, "default");
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), parent);
      assert.equal(r.readFile("edit.txt"), "after\n");
      assert.deepEqual(r.readBytes("add.txt"), Buffer.from([0x61, 0x64, 0x64, 0x00, 0xff]));
      assert.equal(r.exists("delete.txt"), false);

      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr || opened.stdout);
      assert.deepEqual(
        openedFiles(opened.stdout)
          .map((file) => ({ cl: file.cl, path: file.path, action: file.action }))
          .sort((a, b) => a.path.localeCompare(b.path)),
        [
          { cl: parsed.data.changelist, path: "add.txt", action: "add" },
          { cl: parsed.data.changelist, path: "delete.txt", action: "delete" },
          { cl: parsed.data.changelist, path: "edit.txt", action: "edit" },
        ],
      );

      const discarded = await r.runSd(["revert", "-c", parsed.data.changelist, "-a"]);
      assert.equal(discarded.status, 0, discarded.stderr || discarded.stdout);
      assert.equal(r.readFile("edit.txt"), "before\n");
      assert.equal(r.exists("add.txt"), false);
      assert.equal(r.readFile("delete.txt"), "remove me\n");
    } finally {
      r.destroy();
    }
  });

  it("moves a named stream ref, detached HEAD, cached tip, and lastKnownHEAD without moving the base branch", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      assert.equal((await r.runSd(["stream", "create", "feature"])).status, 0);
      const baseBranch = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();
      const { oldTip, parent } = await submitEdit(r, "feature\n");

      const out = await r.runSd(["unsubmit"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const data = envelope(out.stdout).data!;

      assert.equal(data.oldTip, oldTip);
      assert.equal(data.parent, parent);
      assert.equal(r.runGit(["rev-parse", "refs/sd/streams/feature"]).stdout.trim(), parent);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), parent);
      assert.equal(r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim(), baseBranch);

      const streams = /* SAFETY: asserted as the streams.json fields inspected below. */ JSON.parse(fs.readFileSync(path.join(r.workspaceRepoDir(), "streams.json"), "utf8")) as {
        streams: Record<string, { tip?: string }>;
      };
      const state = /* SAFETY: asserted as the state.json field inspected below. */ JSON.parse(fs.readFileSync(r.workspaceStatePath(), "utf8")) as { lastKnownHEAD: string | null };
      const transaction = /* SAFETY: asserted as the unsubmit transaction fields inspected below. */ JSON.parse(
        fs.readFileSync(path.join(r.workspaceWorktreeDir(), "unsubmit-transaction.json"), "utf8"),
      ) as { stream: string | null; phase: string };
      assert.equal(streams.streams.feature?.tip, parent);
      assert.equal(state.lastKnownHEAD, parent);
      assert.equal(transaction.stream, "feature");
      assert.equal(transaction.phase, "complete");
    } finally {
      r.destroy();
    }
  });

  it("refuses a named stream whose HEAD, metadata tip, and stream ref do not identify one tip", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      assert.equal((await r.runSd(["stream", "create", "feature"])).status, 0);
      const { oldTip, parent } = await submitEdit(r, "feature\n");
      const streamsPath = path.join(r.workspaceRepoDir(), "streams.json");
      const streams = /* SAFETY: asserted as the stream fields modified below. */ JSON.parse(
        fs.readFileSync(streamsPath, "utf8"),
      ) as { streams: Record<string, { tip?: string }> };
      streams.streams.feature!.tip = parent;
      fs.writeFileSync(streamsPath, `${JSON.stringify(streams, null, 2)}\n`);

      const out = await r.runSd(["unsubmit"]);
      assert.notEqual(out.status, 0);
      assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, /stream feature metadata|identity/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), oldTip);
      assert.equal(fs.existsSync(path.join(r.workspaceWorktreeDir(), "unsubmit-transaction.json")), false);
    } finally {
      r.destroy();
    }
  });

  it("does not overwrite a concurrent detached HEAD move while unsubmit is in flight", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    const barrierName = "unsubmit-after-head-read-before-cas";
    let sentinel = "";
    let reached = "";
    try {
      assert.equal((await r.runSd(["stream", "create", "feature"])).status, 0);
      const { oldTip, parent } = await submitEdit(r, "feature\n");
      sentinel = barrierPath(r.workspaceRepoDir(), barrierName);
      reached = barrierReachedPath(r.workspaceRepoDir(), barrierName);
      fs.writeFileSync(sentinel, "hold before detached HEAD CAS\n");
      const running = r.runSdAsync(["unsubmit"]);
      await waitForFile(reached);

      const tree = r.runGit(["rev-parse", `${oldTip}^{tree}`]).stdout.trim();
      const foreign = r.runGit(["commit-tree", tree, "-p", oldTip, "-m", "foreign HEAD"]).stdout.trim();
      assert.equal(r.runGit(["update-ref", "--no-deref", "HEAD", foreign, oldTip]).status, 0);
      fs.rmSync(sentinel, { force: true });

      const failed = await running;
      assert.notEqual(failed.status, 0);
      assert.match(`${envelope(failed.stdout).error}\n${envelope(failed.stdout).hint}`, /detached HEAD|incomplete|recovery scan/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), foreign);
      assert.equal(r.runGit(["rev-parse", "refs/sd/streams/feature"]).stdout.trim(), parent);

      assert.equal(r.runGit(["update-ref", "--no-deref", "HEAD", oldTip, foreign]).status, 0);
      const resumed = await r.runSd(["unsubmit"]);
      assert.equal(resumed.status, 0, resumed.stderr || resumed.stdout);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), parent);
    } finally {
      if (sentinel) {
        fs.rmSync(sentinel, { force: true });
      }
      if (reached) {
        fs.rmSync(reached, { force: true });
      }
      r.destroy();
    }
  });

  it("replays a named-stream metadata phase without duplicating tip history", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      assert.equal((await r.runSd(["stream", "create", "feature"])).status, 0);
      await submitEdit(r, "feature\n");
      const first = await r.runSd(["unsubmit"]);
      assert.equal(first.status, 0, first.stderr || first.stdout);

      const streamsPath = path.join(r.workspaceRepoDir(), "streams.json");
      const transactionPath = path.join(r.workspaceWorktreeDir(), "unsubmit-transaction.json");
      const before = /* SAFETY: asserted as the stream fields inspected below. */ JSON.parse(
        fs.readFileSync(streamsPath, "utf8"),
      ) as { streams: Record<string, { tipHistory?: unknown[] }> };
      const historyLength = before.streams.feature?.tipHistory?.length ?? 0;
      const transaction = /* SAFETY: asserted as the transaction phase updated below. */ JSON.parse(
        fs.readFileSync(transactionPath, "utf8"),
      ) as { phase: string };
      transaction.phase = "pending-recorded";
      fs.writeFileSync(transactionPath, `${JSON.stringify(transaction, null, 2)}\n`);

      const resumed = await r.runSd(["unsubmit"]);
      assert.equal(resumed.status, 0, resumed.stderr || resumed.stdout);
      const after = /* SAFETY: asserted as the stream fields inspected below. */ JSON.parse(
        fs.readFileSync(streamsPath, "utf8"),
      ) as { streams: Record<string, { tipHistory?: unknown[] }> };
      assert.equal(after.streams.feature?.tipHistory?.length, historyLength);
    } finally {
      r.destroy();
    }
  });

  it("reopens a rename as one delete and one add", async () => {
    const r = new TestRepo({ seed: [["old.txt", "same bytes\n", "base"]] });
    try {
      await r.open("add", ["new.txt"], { content: "same bytes\n" });
      await r.open("delete", ["old.txt"]);
      const submit = await r.runSd(["submit", "-d", "rename"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const out = await r.runSd(["unsubmit"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const data = envelope(out.stdout).data!;
      assert.deepEqual(data.reopened, { add: 1, edit: 0, delete: 1, total: 2 });
      const opened = await r.runSd(["opened"]);
      assert.deepEqual(
        openedFiles(opened.stdout)
          .map(({ path: repoRel, action }) => ({ path: repoRel, action }))
          .sort((left, right) => left.path.localeCompare(right.path)),
        [
          { path: "new.txt", action: "add" },
          { path: "old.txt", action: "delete" },
        ],
      );
    } finally {
      r.destroy();
    }
  });

  it("refuses tips published to an authoritative bound remote after refreshing it", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "bind", "origin/main"])).status, 0);
      const { oldTip } = await submitEdit(r);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      const out = await r.runSd(["unsubmit"]);
      assert.notEqual(out.status, 0);
      assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, /published|reachable/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), oldTip);
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("fails closed when an authoritative bound remote cannot be refreshed", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    const invalidRemote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-unsubmit-invalid-"))) + path.sep + "remote.git";
    try {
      fs.mkdirSync(path.join(invalidRemote, "refs", "heads"), { recursive: true });
      fs.writeFileSync(path.join(invalidRemote, "refs", "heads", "main"), `${"f".repeat(40)}\n`);
      assert.equal(r.runGit(["remote", "add", "origin", invalidRemote]).status, 0);
      assert.equal((await r.runSd(["stream", "bind", "origin/main"])).status, 0);
      const { oldTip } = await submitEdit(r);

      const out = await r.runSd(["unsubmit"]);
      assert.notEqual(out.status, 0);
      assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, /cannot prove|refresh/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), oldTip);
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(invalidRemote), { recursive: true, force: true });
    }
  });

  it("fails closed when remotes exist but the active line has no authoritative upstream", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    const remote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-unsubmit-unbound-"))) + path.sep + "remote.git";
    try {
      fs.mkdirSync(remote, { recursive: true });
      fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
      const { oldTip } = await submitEdit(r);

      const out = await r.runSd(["unsubmit"]);
      assert.notEqual(out.status, 0);
      assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, /no authoritative upstream|cannot prove/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), oldTip);
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("refuses a tip reachable from any known remote-tracking branch", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const { oldTip } = await submitEdit(r);
      assert.equal(r.runGit(["update-ref", "refs/remotes/archive/main", oldTip]).status, 0);

      const out = await r.runSd(["unsubmit"]);
      assert.notEqual(out.status, 0);
      assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, /remote-tracking|reachable|published/i);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), oldTip);
    } finally {
      r.destroy();
    }
  });

  it("refuses opened, staged, unstaged, and untracked starting states", async () => {
    const cases: Array<{
      name: string;
      prepare(repo: TestRepo): Promise<void> | void;
      expected: RegExp;
    }> = [
      {
        name: "opened",
        prepare: async (repo) => {
          await repo.open("edit", ["a.txt"], { content: "pending\n" });
        },
        expected: /opened file/i,
      },
      {
        name: "staged",
        prepare: (repo) => {
          repo.writeFile("a.txt", "staged\n");
          assert.equal(repo.runGit(["add", "a.txt"]).status, 0);
        },
        expected: /staged index/i,
      },
      {
        name: "unstaged",
        prepare: (repo) => {
          repo.writeFile("a.txt", "unstaged\n");
        },
        expected: /unstaged worktree/i,
      },
      {
        name: "untracked",
        prepare: (repo) => {
          repo.writeFile("new.txt", "untracked\n");
        },
        expected: /untracked files/i,
      },
    ];

    for (const testCase of cases) {
      const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
      try {
        await submitEdit(r);
        await testCase.prepare(r);
        const out = await r.runSd(["unsubmit"]);
        assert.notEqual(out.status, 0, `${testCase.name} state must refuse`);
        assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, testCase.expected);
      } finally {
        r.destroy();
      }
    }
  });

  it("refuses active carry state and merge transactions", async () => {
    const carryRepo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await submitEdit(carryRepo);
      writeCarryJournal(carryRepo.workspaceRepoDir(), "main", [{
        repoRel: "a.txt",
        cls: ["default"],
        action: "edit",
        base: Buffer.from("base\n").toString("base64"),
        ours: Buffer.from("pending\n").toString("base64"),
      }]);
      const carry = await carryRepo.runSd(["unsubmit"]);
      assert.notEqual(carry.status, 0);
      assert.match(`${envelope(carry.stdout).error}\n${envelope(carry.stdout).hint}`, /previous pull|carry|in-flight/i);
    } finally {
      carryRepo.destroy();
    }

    const mergeRepo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await submitEdit(mergeRepo);
      fs.writeFileSync(path.join(mergeRepo.workspaceWorktreeDir(), "merge-transaction.json"), "{}\n");
      const merge = await mergeRepo.runSd(["unsubmit"]);
      assert.notEqual(merge.status, 0);
      assert.match(`${envelope(merge.stdout).error}\n${envelope(merge.stdout).hint}`, /merge transaction/i);
    } finally {
      mergeRepo.destroy();
    }
  });

  it("blocks commands when another worktree owns an incomplete unsubmit transaction", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await r.runSd(["opened"]);
      const other = path.join(r.workspaceRepoDir(), "worktrees", "other");
      fs.mkdirSync(other, { recursive: true });
      fs.writeFileSync(path.join(other, "unsubmit-transaction.json"), `${JSON.stringify({
        version: 1,
        operationId: "other-worktree-operation",
        phase: "prepared",
      })}\n`);

      const out = await r.runSd(["opened"]);
      assert.notEqual(out.status, 0);
      assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, /other-worktree-operation|worktree other|recovery scan/i);

      const scan = await r.runSd(["recovery", "scan"]);
      assert.equal(scan.status, 0, scan.stderr || scan.stdout);
      assert.match(scan.stdout, /other-worktree-operation/);

      const uninit = await r.runSd(["uninit"]);
      assert.notEqual(uninit.status, 0);
      assert.match(`${envelope(uninit.stdout).error}\n${envelope(uninit.stdout).hint}`, /other-worktree-operation|recovery scan/i);
      assert.equal(fs.existsSync(r.workspaceRepoDir()), true);
    } finally {
      r.destroy();
    }
  });

  it("refuses root commits and merge commits", async () => {
    const rootRepo = new TestRepo({ seed: [["a.txt", "root\n", "root"]] });
    try {
      const root = await rootRepo.runSd(["unsubmit"]);
      assert.notEqual(root.status, 0);
      assert.match(`${envelope(root.stdout).error}\n${envelope(root.stdout).hint}`, /root commit|root support/i);
    } finally {
      rootRepo.destroy();
    }

    const mergeRepo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await mergeRepo.runSd(["opened"]);
      const first = mergeRepo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const tree = mergeRepo.runGit(["rev-parse", "HEAD^{tree}"]).stdout.trim();
      const other = mergeRepo.runGit(["commit-tree", tree, "-m", "other"]).stdout.trim();
      const merge = mergeRepo.runGit(["commit-tree", tree, "-p", first, "-p", other, "-m", "merge"]).stdout.trim();
      assert.equal(mergeRepo.runGit(["update-ref", "refs/heads/main", merge, first]).status, 0);

      const out = await mergeRepo.runSd(["unsubmit"]);
      assert.notEqual(out.status, 0);
      assert.match(`${envelope(out.stdout).error}\n${envelope(out.stdout).hint}`, /merge commit|2 parents/i);
    } finally {
      mergeRepo.destroy();
    }
  });

  it("keeps a CAS failure explicitly recoverable, preserves oldTip, and resumes idempotently", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    const sentinelCleanup = () => {
      try {
        fs.rmSync(barrierPath(r.workspaceRepoDir(), "unsubmit-after-ref-read-before-cas"), { force: true });
        fs.rmSync(barrierReachedPath(r.workspaceRepoDir(), "unsubmit-after-ref-read-before-cas"), { force: true });
      } catch {
        // The workspace may not exist if setup failed.
      }
    };
    try {
      const { oldTip, parent } = await submitEdit(r);
      const barrierName = "unsubmit-after-ref-read-before-cas";
      const sentinel = barrierPath(r.workspaceRepoDir(), barrierName);
      fs.writeFileSync(sentinel, "hold before CAS\n");
      const running = r.runSdAsync(["unsubmit"]);
      const transactionPath = path.join(r.workspaceWorktreeDir(), "unsubmit-transaction.json");
      await waitForFile(transactionPath);
      await waitForFile(barrierReachedPath(r.workspaceRepoDir(), barrierName));
      const transaction = /* SAFETY: asserted as the unsubmit transaction fields inspected below. */ JSON.parse(fs.readFileSync(transactionPath, "utf8")) as {
        operationId: string;
        recoveryRef: string;
        targetRef: string;
        phase: string;
        expected: Array<{ path: string; action: string }>;
      };
      assert.equal(transaction.phase, "prepared");
      assert.deepEqual(
        transaction.expected.map(({ path: repoRel, action }) => ({ path: repoRel, action })),
        [{ path: "a.txt", action: "edit" }],
      );

      const tree = r.runGit(["rev-parse", `${oldTip}^{tree}`]).stdout.trim();
      const foreign = r.runGit(["commit-tree", tree, "-p", oldTip, "-m", "racer"]).stdout.trim();
      assert.equal(r.runGit(["update-ref", transaction.targetRef, foreign, oldTip]).status, 0);
      fs.rmSync(sentinel, { force: true });

      const failed = await running;
      assert.notEqual(failed.status, 0);
      assert.match(`${envelope(failed.stdout).error}\n${envelope(failed.stdout).hint}`, /incomplete|recovery scan/i);
      assert.equal(r.runGit(["rev-parse", transaction.recoveryRef]).stdout.trim(), oldTip);

      const blocked = await r.runSd(["opened"]);
      assert.notEqual(blocked.status, 0);
      assert.match(`${envelope(blocked.stdout).error}\n${envelope(blocked.stdout).hint}`, /unsubmit operation|recovery scan/i);

      const scan = await r.runSd(["recovery", "scan"]);
      assert.equal(scan.status, 0, scan.stderr || scan.stdout);
      const recovery = /* SAFETY: asserted as the recovery scan fields inspected below. */ JSON.parse(scan.stdout).data as {
        unsubmits: Array<{ operationId: string; phase: string; recoveryCommand: string; inspectionCommand: string }>;
      };
      assert.deepEqual(recovery.unsubmits, [{
        operationId: transaction.operationId,
        phase: "prepared",
        recoveryCommand: "sd unsubmit",
        inspectionCommand: "sd recovery scan",
        kind: "unsubmit",
        worktree: "main",
        oldTip,
        parent,
        targetRef: transaction.targetRef,
        recoveryRef: transaction.recoveryRef,
        changelist: JSON.parse(fs.readFileSync(transactionPath, "utf8")).changelist,
      }]);

      assert.equal(r.runGit(["update-ref", transaction.targetRef, oldTip, foreign]).status, 0);
      const resumed = await r.runSd(["unsubmit"]);
      assert.equal(resumed.status, 0, resumed.stderr || resumed.stdout);
      const resumedData = envelope(resumed.stdout).data!;
      assert.equal(resumedData.operationId, transaction.operationId);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), parent);

      const retried = await r.runSd(["unsubmit"]);
      assert.equal(retried.status, 0, retried.stderr || retried.stdout);
      assert.deepEqual(envelope(retried.stdout).data, resumedData);
    } finally {
      sentinelCleanup();
      r.destroy();
    }
  });

  for (const { phase, barrierName } of [
    { phase: "prepared", barrierName: "unsubmit-after-prepared" },
    { phase: "ref-moved", barrierName: "unsubmit-after-ref-moved" },
    { phase: "index-restored", barrierName: "unsubmit-after-index-restored" },
    { phase: "pending-recorded", barrierName: "unsubmit-after-pending-recorded" },
    { phase: "state-updated", barrierName: "unsubmit-after-state-updated" },
  ] as const) {
    it(`refuses index drift after the ${phase} transaction boundary`, async () => {
      const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
      let sentinel = "";
      let reached = "";
      try {
        const { oldTip } = await submitEdit(r);
        sentinel = barrierPath(r.workspaceRepoDir(), barrierName);
        reached = barrierReachedPath(r.workspaceRepoDir(), barrierName);
        fs.writeFileSync(sentinel, `hold after ${phase}\n`);
        const running = r.runSdAsync(["unsubmit"]);
        await waitForFile(reached);
        corruptIndexOnly(r);
        fs.rmSync(sentinel, { force: true });

        const failed = await running;
        assert.notEqual(failed.status, 0);
        assert.match(`${envelope(failed.stdout).error}\n${envelope(failed.stdout).hint}`, /git index does not exactly match|incomplete/i);
        const transaction = /* SAFETY: asserted as the transaction phase inspected below. */ JSON.parse(
          fs.readFileSync(path.join(r.workspaceWorktreeDir(), "unsubmit-transaction.json"), "utf8"),
        ) as { phase: string; recoveryRef: string };
        assert.equal(transaction.phase, phase);
        assert.equal(r.runGit(["rev-parse", transaction.recoveryRef]).stdout.trim(), oldTip);
      } finally {
        if (sentinel) {
          fs.rmSync(sentinel, { force: true });
        }
        if (reached) {
          fs.rmSync(reached, { force: true });
        }
        r.destroy();
      }
    });
  }

  it("publishes registry, route, help, schema, journal, and documentation guidance", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const help = await r.runSd(["help", "unsubmit"]);
      assert.equal(help.status, 0, help.stderr || help.stdout);
      assert.match(help.stdout + help.stderr, /sd unsubmit/);
      assert.match(help.stdout + help.stderr, /sd revert -c <cl> -a/);

      const schema = await r.runSd(["schema", "unsubmit"]);
      assert.equal(schema.status, 0, schema.stderr || schema.stdout);
      const schemaData = /* SAFETY: asserted as the schema catalog fields inspected below. */ JSON.parse(schema.stdout) as {
        commands: Array<{
          path: string[];
          input: { positionals: unknown[]; flags: unknown[] };
          output: { schema: string };
        }>;
      };
      assert.deepEqual(schemaData.commands[0]?.path, ["unsubmit"]);
      assert.deepEqual(schemaData.commands[0]?.input, {
        positionals: [],
        flags: [
          {
            name: "-a",
            type: "boolean",
            summary: "Unsubmit the complete verified unpublished range to the derived authoritative merge base; no positional base or long alias is accepted.",
          },
          {
            name: "-n",
            type: "boolean",
            summary: "Preview range validation and aggregate reopening without changing state.",
          },
        ],
      });
      assert.match(schemaData.commands[0]?.output.schema ?? "", /oldTip.*newTip.*changelist.*reopened/);

      const positional = await r.runSd(["unsubmit", "HEAD"]);
      assert.notEqual(positional.status, 0);
      assert.match(positional.stderr + positional.stdout, /too many arguments|usage|unknown/i);
      const option = await r.runSd(["unsubmit", "-f"]);
      assert.notEqual(option.status, 0);
      assert.match(option.stderr + option.stdout, /unknown option|usage/i);

      const readme = fs.readFileSync(path.join(sourceRoot, "README.md"), "utf8");
      assert.match(readme, /sd unsubmit/);
      assert.match(readme, /sd revert -c <cl> -a/);

      const gitCoverage = fs.readFileSync(path.join(sourceRoot, "docs", "GIT-COVERAGE.md"), "utf8");
      assert.match(gitCoverage, /git reset HEAD\^.*sd unsubmit/);

      const journal = fs.readFileSync(path.join(sourceRoot, "docs", "JOURNAL.md"), "utf8");
      assert.match(journal, /sd unsubmit.*recovery/s);
      assert.match(journal, /strict LIFO/);

      const skill = fs.readFileSync(path.join(sourceRoot, ".claude", "skills", "sd", "SKILL.md"), "utf8");
      assert.match(skill, /sd unsubmit/);
      assert.match(skill, /sd revert -c <cl> -a/);
    } finally {
      r.destroy();
    }
  });
});
