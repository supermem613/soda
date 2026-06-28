// Phase B item 2 — carry pending (uncommitted) chunk-owned CLs across a stream
// rebase instead of refusing on opened files. Slice 1 is the clean carry: a
// pending edit to a file the rebase does not touch survives the rebase and stays
// open on the new base. The jj model: a reconcile that holds work in progress
// carries that work forward rather than halting.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function gitIn(cwd: string, args: string[]): { status: number; stdout: string; stderr: string } {
  const r = spawnSync("git", args, {
    cwd,
    encoding: "utf8",
    env: {
      ...process.env,
      GIT_CONFIG_GLOBAL: path.join(cwd, ".gitconfig-none"),
      GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
    },
  });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

describe("pull carries pending CLs across a stream rebase (B item 2)", () => {
  it("carries a clean pending default-CL edit across the rebase instead of refusing", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["carry.txt", "orig\n", "c2"]] });
    try {
      // Fork a stream and give it a commit (edits base.txt).
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Advance the default branch with a disjoint new file.
      await r.runSd(["stream", "default"]);
      await r.open("add", ["mainonly.txt"], { content: "main\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);
      const x2 = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();

      // Back on the stream, make a pending uncommitted edit to a disjoint file.
      await r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "carry.txt"), "orig\nPENDING\n");

      // Pull must carry the pending edit across the rebase, not refuse.
      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);

      // The stream was rebased onto the advanced default.
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x^"]).stdout.trim(),
        x2,
        "stream rebased onto the advanced default",
      );
      // The pending edit survived in the worktree.
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "carry.txt"), "utf8"),
        "orig\nPENDING\n",
        "pending edit carried across the rebase",
      );
      // And it is still opened (pending) — not lost, not committed.
      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      assert.ok(
        opened.data.changelists.flatMap((c) => c.files).some((f) => f.path === "carry.txt"),
        "carry.txt is still opened after the carry",
      );
    } finally {
      r.destroy();
    }
  });

  it("materializes a conflicting pending edit as worktree markers and reports it, without aborting", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      // Fork a stream with a disjoint commit.
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Advance the default branch by changing conf.txt's only line.
      await r.runSd(["stream", "default"]);
      await r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);
      const x2 = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();

      // On the stream, make a conflicting pending edit to the same line.
      await r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING-CHANGE\n");

      // Pull rebases (the stream's commits are disjoint and rebase cleanly) and
      // the conflicting pending edit is materialized, not aborted or dropped.
      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, `carry conflict must not hard-fail: ${pull.stderr}`);

      const json = JSON.stringify(JSON.parse(pull.stdout));
      assert.match(json, /conflicted/, "pull reports a conflicted carry");
      assert.match(json, /conf\.txt/, "pull lists the conflicted path");

      // The stream still advanced onto the new base.
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-x^"]).stdout.trim(),
        x2,
        "the stream rebased onto the advanced default despite the carry conflict",
      );

      // Both sides are preserved in the worktree as conflict markers.
      const conf = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.match(conf, /<{7}/, "conflict markers present");
      assert.match(conf, /PENDING-CHANGE/, "our pending side preserved");
      assert.match(conf, /BASE-CHANGED/, "the rebased base side preserved");
    } finally {
      r.destroy();
    }
  });

  it("preserves both sides of an add/add carry conflict (lossless)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"]] });
    try {
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // The default branch adds same.txt.
      await r.runSd(["stream", "default"]);
      await r.open("add", ["same.txt"], { content: "from-main\n" });
      assert.equal((await r.runSd(["submit", "-d", "main add"])).status, 0);

      // The stream pends a conflicting add of the same path.
      await r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "same.txt"), "from-stream\n");

      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);
      const json = JSON.stringify(JSON.parse(pull.stdout));
      assert.match(json, /conflicted/, "add/add is reported as a conflict");
      assert.match(json, /same\.txt/, "the conflicting path is listed");

      // Neither add is discarded.
      const content = fs.readFileSync(path.join(r.cwd, "same.txt"), "utf8");
      assert.match(content, /from-stream/, "our add preserved");
      assert.match(content, /from-main/, "the rebased base add preserved");
    } finally {
      r.destroy();
    }
  });

  it("preserves the rebased side of a delete/modify carry conflict (lossless)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["del.txt", "orig\nmore\n", "c2"]] });
    try {
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // The default branch modifies del.txt.
      await r.runSd(["stream", "default"]);
      await r.open("edit", ["del.txt"], { content: "orig\nMODIFIED\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);

      // The stream pends a delete of del.txt.
      await r.runSd(["stream", "feature-x"]);
      fs.rmSync(path.join(r.cwd, "del.txt"));

      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);
      const json = JSON.stringify(JSON.parse(pull.stdout));
      assert.match(json, /conflicted/, "delete/modify is reported as a conflict");
      assert.match(json, /del\.txt/, "the conflicting path is listed");

      // The rebased modification is not silently dropped: del.txt still carries
      // the MODIFIED side for the user to resolve.
      assert.ok(fs.existsSync(path.join(r.cwd, "del.txt")), "del.txt is not unconditionally deleted");
      assert.match(fs.readFileSync(path.join(r.cwd, "del.txt"), "utf8"), /MODIFIED/, "rebased side preserved");
    } finally {
      r.destroy();
    }
  });

  it("re-merges an unresolved conflict from its stored sides so repeated pulls do not nest markers", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-nest-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      // Fork a stream with a disjoint commit.
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // A clone advances origin/main by changing conf.txt's only line.
      const up = path.join(tmp, "up");
      assert.equal(gitIn(tmp, ["clone", "-q", remote, up]).status, 0);
      gitIn(up, ["config", "user.email", "u@t"]);
      gitIn(up, ["config", "user.name", "u"]);
      const advanceMain = (line: string) => {
        fs.writeFileSync(path.join(up, "conf.txt"), line);
        gitIn(up, ["add", "conf.txt"]);
        gitIn(up, ["commit", "-qm", `main ${line.trim()}`]);
        assert.equal(gitIn(up, ["push", "-q", "origin", "main"]).status, 0);
      };

      // Stream pends a conflicting edit; first pull conflicts.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
      advanceMain("BASE-1\n");
      assert.equal((await r.runSdRaw(["pull"])).status, 0);
      const afterFirst = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.equal((afterFirst.match(/<{7}/g) ?? []).length, 1, "first pull yields a single-level conflict");

      // Advance origin/main AGAIN and pull WITHOUT resolving the markers, on the
      // same stream.
      advanceMain("BASE-2\n");
      const pull2 = await r.runSdRaw(["pull"]);
      assert.equal(pull2.status, 0, pull2.stderr);

      const afterSecond = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      // The conflict is re-merged from the ORIGINAL pending side against the new
      // base — a single-level conflict, never markers nested inside markers.
      assert.equal((afterSecond.match(/<{7}/g) ?? []).length, 1, "repeated pull stays single-level (no nesting)");
      assert.match(afterSecond, /PENDING/, "our original pending side preserved");
      assert.match(afterSecond, /BASE-2/, "the newest base side present");
      assert.doesNotMatch(afterSecond, /BASE-1/, "the stale intermediate base side is gone");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("preserves edits the user made into the markered file across a later pull", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-edit-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      const up = path.join(tmp, "up");
      assert.equal(gitIn(tmp, ["clone", "-q", remote, up]).status, 0);
      gitIn(up, ["config", "user.email", "u@t"]);
      gitIn(up, ["config", "user.name", "u"]);
      const advanceMain = (line: string) => {
        fs.writeFileSync(path.join(up, "conf.txt"), line);
        gitIn(up, ["add", "conf.txt"]);
        gitIn(up, ["commit", "-qm", `main ${line.trim()}`]);
        assert.equal(gitIn(up, ["push", "-q", "origin", "main"]).status, 0);
      };

      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
      advanceMain("BASE-1\n");
      assert.equal((await r.runSdRaw(["pull"])).status, 0);

      // The user starts working in the markered file, keeping the markers.
      const markered = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), markered + "USER-NOTE\n");

      // A later pull must NOT throw away that hand edit.
      advanceMain("BASE-2\n");
      assert.equal((await r.runSdRaw(["pull"])).status, 0);
      assert.match(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        /USER-NOTE/,
        "edits made into the markered file survive the next pull",
      );
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("treats an identical add/add as a clean carry, not a conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"]] });
    try {
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Default and stream add the SAME path with byte-identical content.
      await r.runSd(["stream", "default"]);
      await r.open("add", ["same.txt"], { content: "identical\n" });
      assert.equal((await r.runSd(["submit", "-d", "main add"])).status, 0);

      await r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "same.txt"), "identical\n");

      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, pull.stderr);
      assert.doesNotMatch(JSON.stringify(JSON.parse(pull.stdout)), /conflicted/, "identical add/add is not a conflict");
      const content = fs.readFileSync(path.join(r.cwd, "same.txt"), "utf8");
      assert.equal(content, "identical\n", "content is the agreed value, with no markers");
    } finally {
      r.destroy();
    }
  });

  it("keeps a named-CL chunk assignment across a clean carry", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [["m.txt", "a\nb\nc\nd\ne\n", "c1"], ["other.txt", "x\n", "c2"]],
    });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-chcarry-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      // Fork a stream with a disjoint commit.
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["other.txt"], { content: "x2\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Pending: edit two separate regions of m.txt, then assign the second to a
      // named CL.
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "A\nb\nc\nd\nE\n");
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", "feat", "m.txt:5-5"])).status, 0);
      const before = JSON.parse((await r.runSdRaw(["chunks", "m.txt"])).stdout) as {
        data: Array<{ cl?: string }>;
      };
      assert.ok(before.data.some((d) => d.cl === "feat"), "the chunk is assigned to feat before the carry");

      // Advance origin/main with a disjoint file and pull (clean carry).
      const up = path.join(tmp, "up");
      assert.equal(gitIn(tmp, ["clone", "-q", remote, up]).status, 0);
      gitIn(up, ["config", "user.email", "u@t"]);
      gitIn(up, ["config", "user.name", "u"]);
      fs.writeFileSync(path.join(up, "z.txt"), "z\n");
      gitIn(up, ["add", "z.txt"]);
      gitIn(up, ["commit", "-qm", "origin work"]);
      assert.equal(gitIn(up, ["push", "-q", "origin", "main"]).status, 0);

      assert.equal((await r.runSdRaw(["pull"])).status, 0);

      // The named-CL chunk ownership survives the rebase.
      const after = JSON.parse((await r.runSdRaw(["chunks", "m.txt"])).stdout) as {
        data: Array<{ cl?: string }>;
      };
      assert.ok(after.data.some((d) => d.cl === "feat"), "the chunk is still assigned to feat after the carry");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
