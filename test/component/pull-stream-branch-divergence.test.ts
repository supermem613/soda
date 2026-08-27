// Stream-to-remote-branch divergence must materialize a durable merge
// transaction:
//
//   true divergence -> records exactly one conflict + a durable MergeTransaction
//   -> markers materialize -> submit refuses -> `sd resolve <file> -a <ref>`
//   clears -> submit yields a CORRECT 2-parent merge commit (never a 1-parent
//   commit that drops the merged parent) -> crash-safe across a kill between the
//   record write and the marker flush.
//
// It is written before any engine change and stays RED until the merge engine +
// MergeTransaction land. The 2-parent assertion is the load-free proof that the
// transaction recorded BOTH merging tips: a missing or wrong transaction would
// finalize as a 1-parent commit and silently drop the merged parent.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

type GitInResultContract = { status: number; stdout: string; stderr: string };
function gitIn(repo: TestRepo, cwd: string, args: string[]): GitInResultContract {
  const prevCwd = repo.cwd;
  const prevGlobal = process.env.GIT_CONFIG_GLOBAL;
  const prevSystem = process.env.GIT_CONFIG_SYSTEM;
  type AssertionContract = { cwd: string };
(/* SAFETY: asserted as AssertionContract. */ repo as AssertionContract).cwd = cwd;
  process.env.GIT_CONFIG_GLOBAL = path.join(cwd, ".gitconfig-none");
  process.env.GIT_CONFIG_SYSTEM = process.platform === "win32" ? "NUL" : "/dev/null";
  try {
    const r = repo.runGit(args);
    return { status: r.status, stdout: r.stdout, stderr: r.stderr };
  } finally {
    type AssertionContract2 = { cwd: string };
(/* SAFETY: asserted as AssertionContract2. */ repo as AssertionContract2).cwd = prevCwd;
    if (prevGlobal === undefined) {
      delete process.env.GIT_CONFIG_GLOBAL;
    } else {
      process.env.GIT_CONFIG_GLOBAL = prevGlobal;
    }
    if (prevSystem === undefined) {
      delete process.env.GIT_CONFIG_SYSTEM;
    } else {
      process.env.GIT_CONFIG_SYSTEM = prevSystem;
    }
  }
}

function initRemoteWorktree(repo: TestRepo, cwd: string, remote: string, branch: string): void {
  fs.mkdirSync(cwd, { recursive: true });
  assert.equal(gitIn(repo, cwd, ["init"]).status, 0);
  assert.equal(gitIn(repo, cwd, ["remote", "add", "origin", remote]).status, 0);
  assert.equal(gitIn(repo, cwd, ["fetch", "-q", "origin", branch]).status, 0);
  const fetched = gitIn(repo, cwd, ["rev-parse", "FETCH_HEAD"]).stdout.trim();
  assert.ok(fetched, "fetch must provide a FETCH_HEAD commit to reset the worktree onto");
  assert.equal(gitIn(repo, cwd, ["reset", "--hard", fetched]).status, 0);
}

interface ConflictRecord {
  path: string;
  base?: string | null;
  ours?: string | null;
  theirs?: string | null;
  viewFlushed?: boolean;
}

/**
 * Drive the worktree + a bound stream into a TRUE stream<->origin/branch
 * divergence: a common base, then the stream advances `conf.txt`'s only line one
 * way while `origin/<branch>` advances the SAME line the other way, so neither
 * tip is an ancestor of the other. Returns the two diverging tip shas, which are
 * the parents the finalized merge commit must carry.
 */
async function makeDivergence(r: TestRepo, tmp: string): Promise<{ streamTip: string; remoteTip: string; remote: string; up: string }> {
  const remote = path.join(tmp, "remote.git");
  assert.equal(gitIn(r, tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
  assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
  assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

  // Fork a stream and publish it to a fresh remote branch `shared`. The push
  // binds feature-x -> origin/shared at the common base (conf.txt == "orig").
  await r.runSd(["stream", "create", "feature-x"]);
  const pushShared = await r.runSd(["push", "shared"]);
  assert.equal(pushShared.status, 0, `sd push shared: ${pushShared.stderr || pushShared.stdout}`);

  // The stream diverges: change conf.txt's only line and submit, advancing the
  // stream tip past the published base.
  await r.open("edit", ["conf.txt"], { content: "STREAM\n" });
  assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);
  const streamTip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();

  // A separate clone advances origin/shared by changing the SAME line, so the
  // two tips truly diverge.
  const up = path.join(tmp, "up");
  initRemoteWorktree(r, up, remote, "shared");
  gitIn(r, up, ["config", "user.email", "u@t"]);
  gitIn(r, up, ["config", "user.name", "u"]);
  fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE\n");
  gitIn(r, up, ["add", "conf.txt"]);
  gitIn(r, up, ["commit", "-qm", "remote edit"]);
  const pushSharedRemote = gitIn(r, up, ["push", "-q", "origin", "HEAD:shared"]);
  assert.equal(pushSharedRemote.status, 0, `git push origin HEAD:shared: ${pushSharedRemote.stderr || pushSharedRemote.stdout}`);
  const remoteTip = gitIn(r, up, ["rev-parse", "HEAD"]).stdout.trim();

  return { streamTip, remoteTip, remote, up };
}

async function makeBoundDefaultStreamDivergence(
  r: TestRepo,
  tmp: string,
): Promise<{ streamTip: string; remoteTip: string }> {
  const remote = path.join(tmp, "remote.git");
  assert.equal(gitIn(r, tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
  assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
  assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);
  assert.equal(r.runGit(["push", "-q", "origin", "HEAD:shared"]).status, 0);

  assert.equal((await r.runSdRaw(["opened"])).status, 0);
  writeStreamBinding(r, "default", "origin", "shared");

  await r.open("edit", ["conf.txt"], { content: "STREAM\n" });
  assert.equal((await r.runSdRaw(["submit", "-d", "default stream edit"])).status, 0);
  const streamTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

  const up = path.join(tmp, "up");
  initRemoteWorktree(r, up, remote, "shared");
  gitIn(r, up, ["config", "user.email", "u@t"]);
  gitIn(r, up, ["config", "user.name", "u"]);
  fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE\n");
  gitIn(r, up, ["add", "conf.txt"]);
  gitIn(r, up, ["commit", "-qm", "remote edit"]);
  assert.equal(gitIn(r, up, ["push", "-q", "origin", "HEAD:shared"]).status, 0);
  const remoteTip = gitIn(r, up, ["rev-parse", "HEAD"]).stdout.trim();

  return { streamTip, remoteTip };
}

/** Read the bound remote branch of a stream from the workspace registry. */
function boundBranch(r: TestRepo, stream: string): string | undefined {
  const streamsPath = path.join(r.workspaceRepoDir(), "streams.json");
  type AssertionContract3 = {
    streams: Record<string, { remoteBranch?: string }>;
  };
const reg = /* SAFETY: asserted as AssertionContract3. */ JSON.parse(fs.readFileSync(streamsPath, "utf8")) as AssertionContract3;
  return reg.streams[stream]?.remoteBranch;
}

function writeStreamBinding(r: TestRepo, stream: string, remote: string, remoteBranch: string): void {
  const streamsPath = path.join(r.workspaceRepoDir(), "streams.json");
  const wtName = path.basename(r.workspaceWorktreeDir());
  type AssertionContract4 = {
        schemaVersion?: number;
        streams?: Record<string, { name?: string; createdAt?: string; remote?: string; remoteBranch?: string }>;
        current?: Record<string, string>;
        defaultBranch?: string;
      };
const reg = fs.existsSync(streamsPath)
    ? (/* SAFETY: asserted as AssertionContract4. */ JSON.parse(fs.readFileSync(streamsPath, "utf8")) as AssertionContract4)
    : { schemaVersion: 4, streams: {}, current: {}, defaultBranch: "main" };
  reg.schemaVersion = 4;
  reg.streams ??= {};
  reg.current ??= {};
  reg.defaultBranch ??= "main";
  reg.current[wtName] = "default";
  reg.streams[stream] ??= { name: stream, createdAt: new Date(0).toISOString() };
  reg.streams[stream].remote = remote;
  reg.streams[stream].remoteBranch = remoteBranch;
  fs.writeFileSync(streamsPath, JSON.stringify(reg));
}

describe("stream<->remote-branch true divergence", () => {
  it("records one conflict + a MergeTransaction, blocks submit, and finalizes a correct 2-parent merge after resolve-by-ref", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-divergence-")));
    try {
      const { streamTip, remoteTip } = await makeDivergence(r, tmp);

      // Pull must RECORD the divergence as a conflict, not refuse.
      const pull = await r.runSdRaw(["pull"]);
      assert.equal(
        pull.status,
        0,
        `divergence must record a pending merge, not refuse: ${pull.stderr || pull.stdout}`,
      );
      const pullJson = JSON.stringify(JSON.parse(pull.stdout));
      assert.match(pullJson, /conflicted/, "pull reports the divergence as conflicted");
      assert.match(pullJson, /conf\.txt/, "the conflicted path is named");

      // Exactly one carried conflict, on conf.txt.
      type AssertionContract5 = { data: Array<{ path?: string }> };
const conflicts = /* SAFETY: asserted as AssertionContract5. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as AssertionContract5;
      assert.equal(
        conflicts.data.filter((c) => c.path === "conf.txt").length,
        1,
        "exactly one conflict is recorded for the diverging line",
      );
      assert.equal(conflicts.data.length, 1, "no other spurious conflicts are recorded");

      // The markers materialize in the worktree, single-level, with both sides.
      const markered = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.equal((markered.match(/<{7}/g) ?? []).length, 1, "single-level conflict markers");
      assert.match(markered, /STREAM/, "the stream side is preserved");
      assert.match(markered, /REMOTE/, "the remote-branch side is preserved");

      // The pending merge transaction is durable and names the bound branch.
      // Its correctness (both merging tips recorded) is proven by the 2-parent
      // finalize below; a wrong transaction would drop a parent.
      assert.match(pullJson, /shared/, "the pull surfaces the bound remote branch in the merge state");

      // Submit must REFUSE while the merge conflict is unresolved.
      const blocked = await r.runSdRaw(["submit", "-d", "premature"]);
      assert.notEqual(blocked.status, 0, "submit refuses while the merge conflict is unresolved");
      assert.match(JSON.parse(blocked.stdout).error, /conflict|unresolved|resolve/i, "submit explains the conflict gate");

      // Resolve BY REF: accept the remote-branch side. The funnel writes that
      // side's exact bytes and clears the record.
      const resolved = await r.runSdRaw(["resolve", "conf.txt", "-a", "origin/shared"]);
      assert.equal(
        resolved.status,
        0,
        `resolve -a <ref> must clear the merge conflict: ${resolved.stderr || resolved.stdout}`,
      );
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        "REMOTE\n",
        "accept origin/shared writes that side's exact bytes, markers gone",
      );
      type AssertionContract6 = { data: unknown[] };
assert.deepEqual(
        (/* SAFETY: asserted as AssertionContract6. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as AssertionContract6).data,
        [],
        "the conflict record is cleared after resolve-by-ref",
      );

      // Finalize: submit yields a CORRECT 2-parent merge commit.
      const submit = await r.runSdRaw(["submit", "-d", "merge origin/shared"]);
      assert.equal(submit.status, 0, `finalize submit must succeed: ${submit.stderr || submit.stdout}`);

      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();
      const parents = r
        .runGit(["rev-list", "--parents", "-n", "1", newTip])
        .stdout.trim()
        .split(/\s+/)
        .slice(1);
      assert.equal(
        parents.length,
        2,
        "finalize builds a 2-parent merge commit, never a 1-parent commit that drops the merged parent",
      );
      assert.ok(parents.includes(streamTip), "the stream tip is a parent of the merge commit");
      assert.ok(parents.includes(remoteTip), "the diverged remote tip is the second parent of the merge commit");

      // The merge tree carries the resolved bytes.
      const mergedConf = r.runGit(["show", `${newTip}:conf.txt`]).stdout;
      assert.equal(mergedConf, "REMOTE\n", "the merge commit's conf.txt is the resolved (accepted) side");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("refuses the default placeholder description when finalizing a pending merge", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-divergence-desc-")));
    try {
      await makeDivergence(r, tmp);
      assert.equal((await r.runSdRaw(["pull"])).status, 0, "the divergence pull records the conflict");
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "-a", "origin/shared"])).status, 0);

      const submit = await r.runSdRaw(["submit", "-d", "default"]);
      assert.notEqual(submit.status, 0, "merge finalize must reject the placeholder description");
      assert.match(JSON.parse(submit.stdout).error, /description/i);
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("is crash-safe: a kill between the record write and the marker flush heals to a single-level conflict", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-divergence-crash-")));
    try {
      await makeDivergence(r, tmp);
      assert.equal((await r.runSdRaw(["pull"])).status, 0, "the divergence pull records the conflict");

      // Reproduce the crash signature: the record exists with viewFlushed:false
      // and the worktree sits at the incoming side (markers never flushed).
      const cj = path.join(r.workspaceWorktreeDir(), "conflicts.json");
      type AssertionContract7 = { version: number; conflicts: ConflictRecord[] };
const state = /* SAFETY: asserted as AssertionContract7. */ JSON.parse(fs.readFileSync(cj, "utf8")) as AssertionContract7;
      const rec = state.conflicts.find((c) => c.path === "conf.txt");
      assert.ok(rec, "the divergence recorded a durable conflict record");
      assert.ok(rec!.theirs != null, "the incoming (theirs) side is stored");
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), Buffer.from(rec!.theirs!, "base64"));
      assert.ok(
        !fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8").includes("<<<<<<<"),
        "precondition: the markers are gone, mimicking the unflushed crash",
      );
      rec!.viewFlushed = false;
      fs.writeFileSync(cj, JSON.stringify(state));

      // Heal must re-materialize the markers from the record and refuse to clear
      // the conflict over the bare incoming bytes.
      const res = await r.runSdRaw(["resolve", "conf.txt"]);
      assert.notEqual(res.status, 0, "resolve must not silently accept the incoming side after a crash");
      const healed = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.equal((healed.match(/<{7}/g) ?? []).length, 1, "heal re-materializes single-level markers, never nested");
      assert.match(healed, /STREAM/, "the stream side is restored by the heal");
      assert.match(healed, /REMOTE/, "the remote-branch side is restored by the heal");
      type AssertionContract8 = { data: unknown[] };
assert.notEqual(
        (/* SAFETY: asserted as AssertionContract8. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as AssertionContract8).data.length,
        0,
        "the conflict record survives the crash and heal",
      );
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("binds an unbound stream when 'sd pull <branch>' diverges, then finalizes the 2-parent merge", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-divergence-bind-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(r, tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      // origin/shared exists independently, forked from main and advanced, but the
      // stream was NEVER pushed to it: the stream is unbound.
      const up = path.join(tmp, "up");
      initRemoteWorktree(r, up, remote, "main");
      gitIn(r, up, ["config", "user.email", "u@t"]);
      gitIn(r, up, ["config", "user.name", "u"]);
      fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE\n");
      gitIn(r, up, ["add", "conf.txt"]);
      gitIn(r, up, ["commit", "-qm", "remote edit"]);
      const pushSharedRemote = gitIn(r, up, ["push", "-q", "origin", "HEAD:shared"]);
      assert.equal(pushSharedRemote.status, 0, `git push origin HEAD:shared: ${pushSharedRemote.stderr || pushSharedRemote.stdout}`);
      const remoteTip = gitIn(r, up, ["rev-parse", "HEAD"]).stdout.trim();

      // The stream forks from main and diverges on the same line, unbound.
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["conf.txt"], { content: "STREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);
      const streamTip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();
      assert.equal(boundBranch(r, "feature-x"), undefined, "precondition: the stream is unbound");

      // `sd pull shared` adopts the branch into the unbound stream and diverges.
      const pull = await r.runSdRaw(["pull", "shared"]);
      assert.equal(pull.status, 0, `unbound divergent pull must record, not refuse: ${pull.stderr || pull.stdout}`);
      assert.match(JSON.stringify(JSON.parse(pull.stdout)), /conflicted/, "the divergence is recorded");

      // The stream is now BOUND to the branch it diverged from.
      assert.equal(boundBranch(r, "feature-x"), "shared", "the divergent pull binds the unbound stream");

      // Resolve and finalize: still a correct 2-parent merge.
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "-a", "origin/shared"])).status, 0);
      assert.equal((await r.runSdRaw(["submit", "-d", "merge"])).status, 0);
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "finalize builds a 2-parent merge");
      assert.ok(parents.includes(streamTip) && parents.includes(remoteTip), "both tips are parents");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("sd pull on the default stream uses the bound remote branch", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-default-bind-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(r, tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      const up = path.join(tmp, "up");
      initRemoteWorktree(r, up, remote, "main");
      gitIn(r, up, ["config", "user.email", "u@t"]);
      gitIn(r, up, ["config", "user.name", "u"]);
      fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE\n");
      gitIn(r, up, ["add", "conf.txt"]);
      gitIn(r, up, ["commit", "-qm", "remote edit"]);
      const pushSharedRemote = gitIn(r, up, ["push", "-q", "origin", "HEAD:shared"]);
      assert.equal(pushSharedRemote.status, 0, `git push origin HEAD:shared: ${pushSharedRemote.stderr || pushSharedRemote.stdout}`);
      const remoteTip = gitIn(r, up, ["rev-parse", "HEAD"]).stdout.trim();

      const streamDefault = await r.runSd(["stream", "switch", "default"]);
      assert.equal(streamDefault.status, 0, `sd stream switch default: ${streamDefault.stderr || streamDefault.stdout}`);
      writeStreamBinding(r, "default", "origin", "shared");
      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, `default-stream pull failed: ${pull.stderr || pull.stdout}`);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), remoteTip, "pull used the bound remote branch tip");
      assert.equal(boundBranch(r, "default"), "shared", "the default stream stays bound to the remote branch");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("finalizes over the recorded incoming tip even if the remote advances mid-resolve; push then refuses the moved remote", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-divergence-cas-")));
    try {
      const { streamTip, remoteTip, up } = await makeDivergence(r, tmp);
      assert.equal((await r.runSdRaw(["pull"])).status, 0, "the divergence is recorded");

      // The remote advances AGAIN while the merge is mid-resolution, and the repo
      // fetches it, so the local remote-tracking ref moves past the recorded tip.
      fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE2\n");
      gitIn(r, up, ["add", "conf.txt"]);
      gitIn(r, up, ["commit", "-qm", "remote edit 2"]);
      const pushSharedRemote = gitIn(r, up, ["push", "-q", "origin", "HEAD:shared"]);
      assert.equal(pushSharedRemote.status, 0, `git push origin HEAD:shared: ${pushSharedRemote.stderr || pushSharedRemote.stdout}`);
      const remoteTip2 = gitIn(r, up, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(r.runGit(["fetch", "-q", "origin"]).status, 0);
      assert.notEqual(remoteTip2, remoteTip, "precondition: the remote moved");

      // Finalize stays offline: it merges over the tip recorded at pull time, so
      // submit succeeds rather than trapping the user with a refusal.
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "-a", "origin/shared"])).status, 0);
      const submit = await r.runSdRaw(["submit", "-d", "merge"]);
      assert.equal(submit.status, 0, `finalize must not be blocked by a moved remote: ${submit.stderr || submit.stdout}`);

      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-x"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.ok(parents.includes(streamTip), "the stream tip is a parent");
      assert.ok(parents.includes(remoteTip), "the merge is over the tip recorded at pull time");
      assert.ok(!parents.includes(remoteTip2), "the merge did not silently absorb the newer remote tip");

      // The real-remote safety is at push: publishing now refuses because origin
      // has work the merge does not contain.
      const push = await r.runSdRaw(["push"]);
      assert.notEqual(push.status, 0, "push refuses to publish over the moved remote");
      assert.match(JSON.stringify(JSON.parse(push.stdout)), /work|moved|diverg/i, "push explains the moved remote");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("refuses a divergent pull while files are opened, then records the merge once they are reverted", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-divergence-opened-")));
    try {
      await makeDivergence(r, tmp);

      // A divergent pull would overlay merged bytes onto the worktree, so it must
      // refuse to clobber an opened file (the same carry/refuse guard as switch
      // and the #1 stream merge), pointing at revert or -f.
      fs.writeFileSync(path.join(r.cwd, "base.txt"), "L1\nLOCAL-EDIT\n");
      const blocked = await r.runSdRaw(["pull"]);
      assert.notEqual(blocked.status, 0, "a divergent pull must refuse while a file is opened");
      assert.match(JSON.parse(blocked.stdout).error, /opened files/i, "the refusal names the opened-files guard");

      // No merge was started: nothing carried, the worktree edit is intact.
      type AssertionContract9 = { data: unknown[] };
assert.deepEqual(
        (/* SAFETY: asserted as AssertionContract9. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as AssertionContract9).data,
        [],
        "the refused pull records no conflict",
      );
      assert.equal(fs.readFileSync(path.join(r.cwd, "base.txt"), "utf8"), "L1\nLOCAL-EDIT\n", "the opened edit is untouched");

      // Once the opened file is reverted, the same pull records the divergence.
      assert.equal((await r.runSdRaw(["revert", "base.txt"])).status, 0, "revert clears the opened file");
      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, `the divergent pull records once the worktree is clean: ${pull.stderr || pull.stdout}`);
      assert.match(JSON.stringify(JSON.parse(pull.stdout)), /conflicted/, "the divergence is now recorded as a merge");
      type AssertionContract10 = { data: Array<{ path?: string }> };
assert.equal(
        (/* SAFETY: asserted as AssertionContract10. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as AssertionContract10).data.filter((c) => c.path === "conf.txt").length,
        1,
        "exactly one conflict is carried after the clean pull",
      );
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("surfaces divergence detail for a bound default stream and repairs it through a pending merge", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-default-bind-repair-")));
    try {
      const { streamTip, remoteTip } = await makeBoundDefaultStreamDivergence(r, tmp);

      const currentTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const preview = await r.runSdRaw(["pull", "-n"]);
      assert.equal(preview.status, 0, `preview pull must report the bound-stream divergence: ${preview.stderr || preview.stdout}`);
      type AssertionContract11 = { data: Array<JsonObject> };
const previewRecord = (/* SAFETY: asserted as AssertionContract11. */ JSON.parse(preview.stdout) as AssertionContract11).data[0]!;
      assert.equal(previewRecord.current, currentTip, "preview reports the current local tip");
      assert.equal(previewRecord.incoming, remoteTip, "preview reports the incoming remote tip");
      assert.equal(runtimeTypeName(previewRecord.mergeBase), "string", "preview reports the merge base");
      assert.notEqual(previewRecord.mergeBase, "", "preview merge base is populated after fetch");
      assert.equal(previewRecord.ahead, 1, "preview reports the local side as one ahead");
      assert.equal(previewRecord.behind, 1, "preview reports the incoming side as one behind");
      assert.equal(previewRecord.bindingRemote, "origin", "preview reports the binding remote");
      assert.equal(previewRecord.bindingRemoteBranch, "shared", "preview reports the binding branch");
      assert.equal(previewRecord.worktreeUpdated, false, "preview reports the worktree as unchanged");
      assert.equal(previewRecord.published, false, "preview reports the stream as unpublished");

      const pull = await r.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, `the bound default-stream pull must record the pending merge: ${pull.stderr || pull.stdout}`);
      type AssertionContract12 = { data: Array<JsonObject> };
const pullRecord = (/* SAFETY: asserted as AssertionContract12. */ JSON.parse(pull.stdout) as AssertionContract12).data[0]!;
      assert.match(JSON.stringify(pullRecord), /conflict|merge|shared/i, "pull surfaces the pending merge state");
      assert.equal(pullRecord.bindingRemoteBranch, "shared", "pull surfaces the bound remote branch in the merge state");

      type AssertionContract13 = { data: Array<{ path?: string }> };
const conflicts = /* SAFETY: asserted as AssertionContract13. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as AssertionContract13;
      assert.equal(conflicts.data.filter((c) => c.path === "conf.txt").length, 1, "exactly one conflict is recorded");

      const markered = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.match(markered, /STREAM/, "the local side is preserved in the conflict markers");
      assert.match(markered, /REMOTE/, "the incoming side is preserved in the conflict markers");

      const resolved = await r.runSdRaw(["resolve", "conf.txt", "-a", "origin/shared"]);
      assert.equal(
        resolved.status,
        0,
        `resolve by ref must accept the incoming side and clear the conflict: ${resolved.stderr || resolved.stdout}`,
      );
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "REMOTE\n", "accepting origin/shared writes the incoming bytes");
      type AssertionContract14 = { data: unknown[] };
assert.deepEqual(
        (/* SAFETY: asserted as AssertionContract14. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as AssertionContract14).data,
        [],
        "the conflict is cleared after resolve-by-ref",
      );

      const cont = await r.runSdRaw(["continue"]);
      assert.equal(cont.status, 0, `continue must finalize the pending merge without raw git: ${cont.stderr || cont.stdout}`);

      const newTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "finalize keeps both diverged tips as parents");
      assert.ok(parents.includes(streamTip), "the local stream tip remains a parent");
      assert.ok(parents.includes(remoteTip), "the incoming remote tip remains a parent");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
 
});
