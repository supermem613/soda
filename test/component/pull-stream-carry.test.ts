// Carry pending (uncommitted) chunk-owned CLs across a stream rebase instead of
// refusing on opened files. A pending edit to a file the rebase does not touch
// survives the rebase and stays open on the new base.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";

function initBareRemote(repo: TestRepo, parentDir: string, branch = "main"): string {
  const remote = path.join(parentDir, "remote.git");
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), `ref: refs/heads/${branch}\n`);
  assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
  const push = repo.runGit(["push", "-q", "origin", branch]);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);
  return remote;
}

function advanceRemoteBranch(remote: string, branch: string, rel: string, content: string, message: string): string {
  const other = new TestRepo();
  try {
    assert.equal(other.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
    assert.equal(other.runGit(["fetch", "-q", "origin", branch]).status, 0, "remote fetch failed");
    assert.equal(other.runGit(["checkout", "-q", "FETCH_HEAD"]).status, 0, "remote checkout failed");
    const tip = other.runGit(["rev-parse", "HEAD"]).stdout.trim();
    assert.equal(other.runGit(["update-ref", `refs/heads/${branch}`, tip]).status, 0, "remote branch create failed");
    assert.equal(other.runGit(["checkout", "-q", branch]).status, 0, "remote branch checkout failed");
    other.writeFile(rel, content);
    assert.equal(other.runGit(["add", rel]).status, 0, "remote add failed");
    assert.equal(other.runGit(["commit", "-qm", message]).status, 0, "remote commit failed");
    const push = other.runGit(["push", "-q", "origin", branch]);
    assert.equal(push.status, 0, `remote push failed: ${push.stderr}`);
    return other.runGit(["rev-parse", "HEAD"]).stdout.trim();
  } finally {
    other.destroy();
  }
}

describe("pull carries pending CLs across a stream rebase (B item 2)", () => {
  it("carries a clean pending default-CL edit across the rebase instead of refusing", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["carry.txt", "orig\n", "c2"]] });
    try {
      // Fork a stream and give it a commit (edits base.txt).
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Advance the default branch with a disjoint new file.
      await r.runSd(["stream", "switch", "default"]);
      await r.open("add", ["mainonly.txt"], { content: "main\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);
      const x2 = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();

      // Back on the stream, make a pending uncommitted edit to a disjoint file.
      await r.runSd(["stream", "switch", "feature-x"]);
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
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> }; }. */ JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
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

  it("materializes a conflicting pending edit as worktree markers and reports it, without aborting", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      // Fork a stream with a disjoint commit.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Advance the default branch by changing conf.txt's only line.
      await r.runSd(["stream", "switch", "default"]);
      await r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);
      const x2 = r.runGit(["rev-parse", "refs/heads/main"]).stdout.trim();

      // On the stream, make a conflicting pending edit to the same line.
      await r.runSd(["stream", "switch", "feature-x"]);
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

  it("preserves both sides of an add/add carry conflict (lossless)", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // The default branch adds same.txt.
      await r.runSd(["stream", "switch", "default"]);
      await r.open("add", ["same.txt"], { content: "from-main\n" });
      assert.equal((await r.runSd(["submit", "-d", "main add"])).status, 0);

      // The stream pends a conflicting add of the same path.
      await r.runSd(["stream", "switch", "feature-x"]);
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

  it("preserves the rebased side of a delete/modify carry conflict (lossless)", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["del.txt", "orig\nmore\n", "c2"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // The default branch modifies del.txt.
      await r.runSd(["stream", "switch", "default"]);
      await r.open("edit", ["del.txt"], { content: "orig\nMODIFIED\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);

      // The stream pends a delete of del.txt.
      await r.runSd(["stream", "switch", "feature-x"]);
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

  it("re-merges an unresolved conflict from its stored sides so repeated pulls do not nest markers", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-nest-")));
    try {
      const remote = initBareRemote(r, tmp, "main");

      // Fork a stream with a disjoint commit.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // A clone advances origin/main by changing conf.txt's only line.
      const advanceMain = (line: string) => {
        advanceRemoteBranch(remote, "main", "conf.txt", line, `main ${line.trim()}`);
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

  it("preserves edits the user made into the markered file across a later pull", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-edit-")));
    try {
      const remote = initBareRemote(r, tmp, "main");

      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      const advanceMain = (line: string) => {
        advanceRemoteBranch(remote, "main", "conf.txt", line, `main ${line.trim()}`);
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

  it("treats an identical add/add as a clean carry, not a conflict", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Default and stream add the SAME path with byte-identical content.
      await r.runSd(["stream", "switch", "default"]);
      await r.open("add", ["same.txt"], { content: "identical\n" });
      assert.equal((await r.runSd(["submit", "-d", "main add"])).status, 0);

      await r.runSd(["stream", "switch", "feature-x"]);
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

  it("keeps a named-CL chunk assignment across a clean carry", async () => {
    const r = new TestRepo({
      seed: [["m.txt", "a\nb\nc\nd\ne\n", "c1"], ["other.txt", "x\n", "c2"]],
    });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-chcarry-")));
    try {
      const remote = initBareRemote(r, tmp, "main");

      // Fork a stream with a disjoint commit.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["other.txt"], { content: "x2\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

      // Pending: edit two separate regions of m.txt, then assign the second to a
      // named CL.
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "A\nb\nc\nd\nE\n");
      assert.equal((await r.runSd(["change", "feat"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", "feat", "m.txt:5-5"])).status, 0);
      const before = /* SAFETY: asserted as { data: Array<{ cl?: string }>; }. */ JSON.parse((await r.runSdRaw(["chunks", "m.txt"])).stdout) as {
        data: Array<{ cl?: string }>;
      };
      assert.ok(before.data.some((d) => d.cl === "feat"), "the chunk is assigned to feat before the carry");

      // Advance origin/main with a disjoint file and pull (clean carry).
      advanceRemoteBranch(remote, "main", "z.txt", "z\n", "origin work");

      assert.equal((await r.runSdRaw(["pull"])).status, 0);

      // The named-CL chunk ownership survives the rebase.
      const after = /* SAFETY: asserted as { data: Array<{ cl?: string }>; }. */ JSON.parse((await r.runSdRaw(["chunks", "m.txt"])).stdout) as {
        data: Array<{ cl?: string }>;
      };
      assert.ok(after.data.some((d) => d.cl === "feat"), "the chunk is still assigned to feat after the carry");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
