// Component scenarios for reconcile-as-rebase on streams. On a named stream,
// `sd pull` rebases the stream's commits onto the advanced base instead of
// refusing on detached HEAD. It fetches and advances the default branch when
// needed, and represents conflicts as first-class data.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import os from "node:os";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function assertGitOk(result: { status: number; stdout: string; stderr: string }, context: string): void {
  assert.equal(result.status, 0, `${context}\n${result.stderr || result.stdout}`);
}

function initBareRemote(repo: TestRepo, remotePath: string): void {
  assertGitOk(repo.runGit(["init", "--bare", "-b", "main", remotePath]), `init bare remote ${remotePath}`);
}

function addRemote(repo: TestRepo, remoteName: string, remotePath: string): void {
  assertGitOk(repo.runGit(["remote", "add", remoteName, remotePath]), `add remote ${remoteName} ${remotePath}`);
}

function pushBranch(repo: TestRepo, remoteName: string, branch: string): void {
  assertGitOk(repo.runGit(["push", "-q", remoteName, branch]), `push ${branch} to ${remoteName}`);
}

function fetchAndReset(repo: TestRepo, remoteName: string, branch: string): void {
  assertGitOk(repo.runGit(["fetch", "-q", remoteName]), `fetch ${remoteName}`);
  assertGitOk(repo.runGit(["reset", "--hard", `${remoteName}/${branch}`]), `reset ${branch} to ${remoteName}/${branch}`);
}

describe("pull / stream rebase", () => {
  it("rebases a named stream onto the advanced default branch tip", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      const x = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      // Build a one-commit stream off X, editing a.txt.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("add", ["a.txt"], { content: "from stream\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream work"])).status, 0);
      const y = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(y, x);

      // Advance default to X2 with an unrelated file (no rebase conflict).
      await r.runSd(["stream", "switch", "default"]);
      await r.open("add", ["b.txt"], { content: "on main\n" });
      assert.equal((await r.runSd(["submit", "-d", "main work"])).status, 0);
      const x2 = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();
      assert.notEqual(x2, x);

      // Back on the stream, pull rebases it onto X2.
      await r.runSd(["stream", "switch", "feature-x"]);
      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);

      const tip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();
      const parent = r.runGit(["rev-parse", "refs/sd/streams/feature-x^"]).stdout.trim();
      assert.equal(parent, x2, "the stream's single commit now sits on top of the new default tip");
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), tip, "HEAD follows the rebased tip");
      assert.equal(r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim(), x2, "the base branch is untouched");

      // Both files are present in the rebased worktree.
      assert.ok(r.exists("a.txt"), "stream's file preserved");
      assert.ok(r.exists("b.txt"), "new base's file present");
    } finally {
      r.destroy();
    }
  });

  it("is a no-op when the stream is already on the latest default tip", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("add", ["a.txt"], { content: "x\n" });
      await r.runSd(["submit", "-d", "stream work"]);
      const before = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();

      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim(),
        before,
        "no rebase when already current with default",
      );
    } finally {
      r.destroy();
    }
  });
});

describe("pull / stream rebase over a remote", () => {
  it("fetches, advances the local default, then rebases the stream onto it", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-b2-")));
    const up = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      const remote = path.join(tmp, "remote.git");
      initBareRemote(r, remote);
      addRemote(r, "origin", remote);
      pushBranch(r, "origin", "main");
      const x = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      // Fork a stream at X.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("add", ["a.txt"], { content: "from stream\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream work"])).status, 0);

      // A second repo advances origin/main to X2 (unrelated file).
      up.setGitConfig("user.email", "u@t");
      up.setGitConfig("user.name", "u");
      addRemote(up, "origin", remote);
      fetchAndReset(up, "origin", "main");
      up.writeFile("b.txt", "on origin\n");
      up.runGit(["add", "b.txt"]);
      up.runGit(["commit", "-qm", "origin work"]);
      pushBranch(up, "origin", "main");
      const x2 = up.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(x2, x);

      // On the stream, pull fetches, fast-forwards local main to X2, rebases.
      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);

      assert.equal(
        r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim(),
        x2,
        "local default fast-forwarded to origin",
      );
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x^"]).stdout.trim(),
        x2,
        "the stream was rebased onto the advanced default",
      );
    } finally {
      r.destroy();
      up.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});

describe("pull / stream rebase conflict", () => {
  it("surfaces a conflicted status with the unmerged paths and leaves the stream tip untouched", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      // Fork a stream at c1 and change base.txt on it.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "stream change\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);
      const streamTip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();

      // Advance the default branch with a conflicting change to the same line.
      await r.runSd(["stream", "switch", "default"]);
      await r.open("edit", ["base.txt"], { content: "mainline change\n" });
      assert.equal((await r.runSd(["submit", "-d", "mainline edit"])).status, 0);

      // Back on the stream, pulling must rebase onto the advanced default and
      // hit a conflict on base.txt. The conflict is first-class data, not a
      // hard abort error.
      await r.runSd(["stream", "switch", "feature-x"]);
      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);

      const json = JSON.stringify(JSON.parse(pull.stdout));
      assert.match(json, /conflicted/, "pull reports a conflicted status");
      assert.match(json, /base\.txt/, "pull lists the conflicted path");

      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim(),
        streamTip,
        "the stream tip is unchanged after a conflicted pull",
      );
      // git is not left mid-rebase.
      assert.equal(
        fs.existsSync(path.join(r.cwd, ".git", "rebase-merge")) ||
          fs.existsSync(path.join(r.cwd, ".git", "rebase-apply")),
        false,
        "no rebase is left in progress",
      );
    } finally {
      r.destroy();
    }
  });
});

describe("pull / sync stream semantics (Shadow hardening)", () => {
  it("refuses sd sync on an unbound named stream without rebasing or publishing it", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("add", ["a.txt"], { content: "x\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream work"])).status, 0);
      const before = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();

      const sync = await r.runSd(["sync"]);
      assert.notEqual(sync.status, 0, "sd sync on a stream must not succeed silently");
      const response = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(sync.stdout) as { error?: string; hint?: string };
      // Exact message literals belong to sync-bound-named-stream.test.ts; do not repeat them here.
      assert.deepEqual(
        {
          hasError: isRuntimeString(response.error) && response.error.length > 0,
          hasHint: isRuntimeString(response.hint) && response.hint.length > 0,
        },
        { hasError: true, hasHint: true },
      );
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim(),
        before,
        "a refused sync leaves the stream untouched",
      );
    } finally {
      r.destroy();
    }
  });

  it("honors a non-origin remote (-r) when fetching the default for a stream rebase", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-b2r-")));
    const up = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      const remote = path.join(tmp, "up.git");
      initBareRemote(r, remote);
      // No 'origin' — only a non-default remote name.
      addRemote(r, "upstream", remote);
      pushBranch(r, "upstream", "main");

      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("add", ["a.txt"], { content: "from stream\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream work"])).status, 0);

      up.setGitConfig("user.email", "u@t");
      up.setGitConfig("user.name", "u");
      addRemote(up, "upstream", remote);
      fetchAndReset(up, "upstream", "main");
      up.writeFile("b.txt", "on upstream\n");
      up.runGit(["add", "b.txt"]);
      up.runGit(["commit", "-qm", "upstream work"]);
      pushBranch(up, "upstream", "main");
      const x2 = up.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const pull = await r.runSd(["pull", "-r", "upstream"]);
      assert.equal(pull.status, 0, pull.stderr);
      assert.equal(
        r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim(),
        x2,
        "local default fast-forwarded from the named remote",
      );
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x^"]).stdout.trim(),
        x2,
        "stream rebased onto the named remote's advanced default",
      );
    } finally {
      r.destroy();
      up.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("preview reflects the advanced remote default without moving any refs", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-b2n-")));
    const up = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      const remote = path.join(tmp, "remote.git");
      initBareRemote(r, remote);
      addRemote(r, "origin", remote);
      pushBranch(r, "origin", "main");

      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("add", ["a.txt"], { content: "from stream\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream work"])).status, 0);
      const streamBefore = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();
      const mainBefore = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();

      up.setGitConfig("user.email", "u@t");
      up.setGitConfig("user.name", "u");
      addRemote(up, "origin", remote);
      fetchAndReset(up, "origin", "main");
      up.writeFile("b.txt", "on origin\n");
      up.runGit(["add", "b.txt"]);
      up.runGit(["commit", "-qm", "origin work"]);
      pushBranch(up, "origin", "main");

      const preview = await r.runSdRaw(["pull", "-n"]);
      assert.equal(preview.status, 0, preview.stderr);
      assert.match(JSON.stringify(JSON.parse(preview.stdout)), /preview/i, "preview reports a non-up-to-date plan");

      // No refs moved by the preview.
      assert.equal(r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim(), mainBefore, "preview did not move main");
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim(),
        streamBefore,
        "preview did not move the stream",
      );
    } finally {
      r.destroy();
      up.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("carries a pending opened file across a pull that fast-forwards from a remote", async () => {
    const r = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-b2g-")));
    const up = new TestRepo({ seed: [["base.txt", "base\n", "c1"]] });
    try {
      const remote = path.join(tmp, "remote.git");
      initBareRemote(r, remote);
      addRemote(r, "origin", remote);
      pushBranch(r, "origin", "main");

      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("add", ["a.txt"], { content: "from stream\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream work"])).status, 0);

      // Advance origin/main with a disjoint file.
      up.setGitConfig("user.email", "u@t");
      up.setGitConfig("user.name", "u");
      addRemote(up, "origin", remote);
      fetchAndReset(up, "origin", "main");
      up.writeFile("b.txt", "on origin\n");
      up.runGit(["add", "b.txt"]);
      up.runGit(["commit", "-qm", "origin work"]);
      pushBranch(up, "origin", "main");
      const x2 = up.runGit(["rev-parse", "HEAD"]).stdout.trim();

      // Open a disjoint pending file on the stream, then pull. It carries the
      // pending edit across the rebase instead of refusing.
      await r.open("add", ["dirty.txt"], { content: "uncommitted\n" });
      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);

      assert.equal(
        r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim(),
        x2,
        "local default fast-forwarded to origin",
      );
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x^"]).stdout.trim(),
        x2,
        "the stream was rebased onto the advanced default",
      );
      // The pending edit survived the carry and is still opened.
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "dirty.txt"), "utf8"),
        "uncommitted\n",
        "pending file carried across the rebase",
      );
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> }; }. */ JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      assert.ok(
        opened.data.changelists.flatMap((c) => c.files).some((f) => f.path === "dirty.txt"),
        "dirty.txt is still opened after the carry",
      );
    } finally {
      r.destroy();
      up.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
