// Native sidequest lifecycle — the executable spec for `sd sidequest`.
//
// A sidequest is a named, disposable git linked worktree bound 1:1 to a stream:
// an isolated unit of work an agent STARTS, then FINISHES (folds back into the
// origin LOCAL repo with no remote, as a 2-parent merge) or ABANDONS (discards).
// `sd sidequest path <name>` prints its worktree path (a CLI can't change the
// caller's cwd). `sd sidequest list` reports how far the origin has advanced
// since the fork point so an agent can decide to finish or rebase.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { testGitBackend } from "../support/testBackend.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-root-")));
}

function readSidequestRegistryEntry(r: TestRepo, name: string): {
  baseSha: string;
  stream: string;
  originRef: string;
  originStream: string;
  path: string;
  state: string;
} {
  const p = path.join(r.home, ".sd", "sidequests.json");
  const registry = /* SAFETY: asserted as { sidequests: Record<string, { baseSha: string; stream: string; originRef: string; originStream: string; path: string; state: string }>; }. */ JSON.parse(fs.readFileSync(p, "utf8")) as {
    sidequests: Record<string, { baseSha: string; stream: string; originRef: string; originStream: string; path: string; state: string }>;
  };
  return registry.sidequests[name];
}

function rewriteSidequestRegistryEntry(r: TestRepo, name: string, patch: JsonObject): void {
  const p = path.join(r.home, ".sd", "sidequests.json");
  const registry = /* SAFETY: asserted as { sidequests: Record<string, JsonObject>; }. */ JSON.parse(fs.readFileSync(p, "utf8")) as {
    sidequests: Record<string, JsonObject>;
  };
  registry.sidequests[name] = { ...registry.sidequests[name], ...patch };
  fs.writeFileSync(p, JSON.stringify(registry, null, 2) + "\n");
}

function withOrigin(r: TestRepo): string {
  const remote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-remote-"))) + path.sep + "remote.git";
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
  assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
  assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0, "seed push failed");
  return remote;
}

function remoteTip(r: TestRepo, branch: string): string {
  const ls = r.runGit(["ls-remote", "origin", branch]).stdout.trim();
  return ls.split(/\s+/)[0] ?? "";
}

function advanceRemoteBranchWithFile(remote: string, branch: string, file: string, content: string): string {
  // Lean pusher: init a disposable memgit workdir and fetch the disk-backed bare
  // remote. Avoids TestRepo template copy + seed commit + soda home per tick.
  const work = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-remote-adv-")));
  try {
    assert.equal(testGitBackend.init(work).status, 0, "init pusher");
    assert.equal(testGitBackend.run(["config", "user.name", "tester"], { cwd: work }).status, 0, "user.name");
    assert.equal(testGitBackend.run(["config", "user.email", "t@t"], { cwd: work }).status, 0, "user.email");
    assert.equal(testGitBackend.run(["remote", "add", "origin", remote], { cwd: work }).status, 0, "remote add");
    assert.equal(testGitBackend.run(["fetch", "-q", "origin", branch], { cwd: work }).status, 0, "fetch");
    assert.equal(testGitBackend.run(["checkout", "-q", "FETCH_HEAD"], { cwd: work }).status, 0, "checkout FETCH_HEAD");
    const tip = testGitBackend.run(["rev-parse", "HEAD"], { cwd: work }).stdout.toString("utf8").trim();
    assert.equal(testGitBackend.run(["update-ref", "refs/heads/" + branch, tip], { cwd: work }).status, 0, "update-ref");
    assert.equal(testGitBackend.run(["checkout", "-q", branch], { cwd: work }).status, 0, "checkout branch");
    fs.writeFileSync(path.join(work, file), content);
    assert.equal(testGitBackend.run(["add", file], { cwd: work }).status, 0, "add");
    assert.equal(testGitBackend.run(["commit", "-q", "-m", "remote update"], { cwd: work }).status, 0, "commit");
    assert.equal(testGitBackend.run(["push", "-q", "origin", branch], { cwd: work }).status, 0, "push");
    return testGitBackend.run(["rev-parse", "HEAD"], { cwd: work }).stdout.toString("utf8").trim();
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

function advanceRemoteBranch(remote: string, branch: string, content: string): string {
  return advanceRemoteBranchWithFile(remote, branch, "app.txt", content);
}

describe("sd sidequest — native worktree lifecycle", () => {
  it("uses configured sidequest.sparse when -z is omitted", async () => {
    const r = new TestRepo({
      seed: [
        ["src/app.ts", "export const app = 1;\n", "src"],
        ["docs/readme.md", "# docs\n", "docs"],
        ["other/keep.txt", "other\n", "other"],
      ],
    });
    const root = mkRoot();
    try {
      const setSparse = await r.runSd(["config", "set", "sidequest.sparse", "src,docs"]);
      assert.equal(setSparse.status, 0, `config set failed: ${setSparse.stderr || setSparse.stdout}`);

      const start = await r.runSd(["sidequest", "start", "configured", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      assert.equal(fs.readFileSync(path.join(sqPath, "src", "app.ts"), "utf8"), "export const app = 1;\n");
      assert.equal(fs.readFileSync(path.join(sqPath, "docs", "readme.md"), "utf8"), "# docs\n");

      const sparseList = r.runGitIn(sqPath, ["sparse-checkout", "list"]);
      assert.equal(sparseList.status, 0, `sparse-checkout list failed: ${sparseList.stderr || sparseList.stdout}`);
      assert.deepEqual(sparseList.stdout.trim().split(/\r?\n/).sort(), ["docs", "src"]);
    } finally {
      await r.runSd(["sidequest", "abandon", "configured", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("rejects empty configured sidequest.sparse segments before registering the sidequest", async () => {
    const r = new TestRepo({ seed: [["src/app.ts", "export const app = 1;\n", "src"]] });
    const root = mkRoot();
    try {
      const setSparse = await r.runSd(["config", "set", "sidequest.sparse", "src,,docs"]);
      assert.equal(setSparse.status, 0, `config set failed: ${setSparse.stderr || setSparse.stdout}`);

      const start = await r.runSd(["sidequest", "start", "bad-sparse", "-r", root, "-s", "off"]);
      assert.notEqual(start.status, 0, "configured sparse paths with an empty segment should fail");
      assert.match(JSON.parse(start.stdout).error, /sidequest\.sparse|empty|segment/i, "the failure explains the configured sparse path");

      const list = /* SAFETY: asserted as { data: Array<{ name?: string }> }. */ JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string }> };
      assert.equal(list.data.filter((d) => d.name === "bad-sparse").length, 0, "bad configured sparse start is not registered");
    } finally {
      await r.runSd(["sidequest", "abandon", "bad-sparse", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("lets explicit -z override configured sidequest.sparse", async () => {
    const r = new TestRepo({
      seed: [
        ["src/app.ts", "export const app = 1;\n", "src"],
        ["docs/readme.md", "# docs\n", "docs"],
      ],
    });
    const root = mkRoot();
    try {
      const setSparse = await r.runSd(["config", "set", "sidequest.sparse", "src"]);
      assert.equal(setSparse.status, 0, `config set failed: ${setSparse.stderr || setSparse.stdout}`);

      const start = await r.runSd(["sidequest", "start", "cli-sparse", "-r", root, "-s", "off", "-z", "docs"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      assert.equal(fs.readFileSync(path.join(sqPath, "docs", "readme.md"), "utf8"), "# docs\n");
      const sparseList = r.runGitIn(sqPath, ["sparse-checkout", "list"]);
      assert.equal(sparseList.status, 0, `sparse-checkout list failed: ${sparseList.stderr || sparseList.stdout}`);
      assert.deepEqual(sparseList.stdout.trim().split(/\r?\n/), ["docs"]);
    } finally {
      await r.runSd(["sidequest", "abandon", "cli-sparse", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("repairs a missing current stream binding before starting a sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const p = path.join(r.cwd, ".sd", "streams.json");
      fs.mkdirSync(path.dirname(p), { recursive: true });
      fs.writeFileSync(
        p,
        JSON.stringify(
          {
            schemaVersion: 4,
            streams: {
              default: { name: "default", createdAt: "1970-01-01T00:00:00.000Z" },
            },
            current: {},
          },
          null,
          2,
        ) + "\n",
      );

      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const repaired = /* SAFETY: asserted as { current: Record<string, string> }. */ JSON.parse(fs.readFileSync(p, "utf8")) as { current: Record<string, string> };
      assert.equal(repaired.current.main, "default", "the origin worktree's current binding is repaired to default");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("starts a sidequest, finishes its work as a 2-parent local merge with no remote, then prunes", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const mainBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const started = /* SAFETY: asserted as { ok: boolean; data: Array<{ name?: string; path?: string; stream?: string; status?: string }>; }. */ JSON.parse(start.stdout) as {
        ok: boolean;
        data: Array<{ name?: string; path?: string; stream?: string; status?: string }>;
      };
      assert.ok(started.ok, "start emits an ok envelope");
      const rec = started.data.find((d) => d.name === "feat") ?? started.data[0];
      assert.equal(rec.status, "started", "start reports the started status");
      const sqPath = rec.path!;
      assert.ok(sqPath && fs.existsSync(sqPath), "sidequest worktree dir exists on disk");
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim(),
        mainBefore,
        "the sidequest stream forks at the origin's current HEAD",
      );
      assert.equal(
        r.runGit(["symbolic-ref", "--quiet", "HEAD"]).stdout.trim(),
        "refs/heads/main",
        "starting a sidequest leaves the origin worktree attached to main",
      );

      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      const sub = await r.runSdIn(sqPath, ["submit", "-d", "feat work"]);
      assert.equal(sub.status, 0, `submit inside the sidequest failed: ${sub.stderr || sub.stdout}`);
      const featTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();
      assert.notEqual(featTip, mainBefore, "the sidequest commit advanced the sidequest stream");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const finished = JSON.parse(finish.stdout).data[0];
      assert.equal(finished.status, "finished", "finish reports the finished status");
      // OUTPUT.md s7: a value that can repeat is an explicit array, never a
      // cardinality-varying scalar. parents is the two merged tips.
      assert.ok(Array.isArray(finished.parents), "finish emits parents as an explicit array");
      assert.equal(finished.parents.length, 2, "parents lists both merged tips");
      assert.ok(finished.parents.includes(mainBefore) && finished.parents.includes(featTip), "parents are the two tips");

      const mainAfter = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(mainAfter, mainBefore, "finish advanced main");
      const parents = r
        .runGit(["rev-list", "--parents", "-n", "1", mainAfter])
        .stdout.trim()
        .split(/\s+/)
        .slice(1);
      assert.equal(parents.length, 2, "finish builds a 2-parent merge commit");
      assert.ok(parents.includes(mainBefore), "the previous main tip is a parent");
      assert.ok(parents.includes(featTip), "the sidequest tip is the second parent");
      assert.equal(r.runGit(["show", `${mainAfter}:app.txt`]).stdout, "v2\n", "the sidequest change is folded into main");
      assert.equal(
        r.runGit(["symbolic-ref", "--quiet", "HEAD"]).stdout.trim(),
        "refs/heads/main",
        "finishing into the default branch keeps HEAD attached",
      );
      assert.equal(r.runGit(["remote"]).stdout.trim(), "", "no remote exists or was touched");

      assert.ok(!fs.existsSync(sqPath), "the sidequest worktree dir is removed");
      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/feat"]).status,
        0,
        "the sidequest stream ref is deleted",
      );
      const list = /* SAFETY: asserted as { data: Array<{ name?: string }> }. */ JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string }> };
      assert.equal(list.data.filter((d) => d.name === "feat").length, 0, "the sidequest is removed from the registry");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses to abandon a sidequest with uncommitted work unless forced, then prunes on -f", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "wip", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "wip\n");

      const refused = await r.runSd(["sidequest", "abandon", "wip"]);
      assert.notEqual(refused.status, 0, "abandon refuses while the sidequest has uncommitted work");
      assert.match(JSON.parse(refused.stdout).error, /uncommitted|unfinished/i, "abandon explains the gate");
      assert.ok(fs.existsSync(sqPath), "the sidequest is left intact after a refused abandon");

      const forced = await r.runSd(["sidequest", "abandon", "wip", "-f"]);
      assert.equal(forced.status, 0, `forced abandon failed: ${forced.stderr || forced.stdout}`);
      assert.equal(JSON.parse(forced.stdout).data[0].status, "abandoned", "forced abandon reports abandoned");
      assert.ok(!fs.existsSync(sqPath), "forced abandon removes the worktree dir");
      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/wip"]).status,
        0,
        "forced abandon deletes the sidequest stream ref",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes from inside the sidequest, folding the work into the origin ref", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feat work"])).status, 0, "submit in sidequest");
      const featTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();
      const originBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const fin = /* SAFETY: asserted as { status: string; commit: string; parents: string[] }. */ JSON.parse(finish.stdout).data[0] as { status: string; commit: string; parents: string[] };
      assert.equal(fin.status, "finished", "finish from inside lands the merge");
      assert.deepEqual(fin.parents, [originBefore, featTip], "the fold records a 2-parent merge of origin and stream tips");

      const originAfter = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(originAfter, fin.commit, "the origin ref advances to the merge commit");
      assert.equal(
        r.runGit(["rev-parse", `${originAfter}:app.txt`]).stdout.trim(),
        r.runGit(["rev-parse", `${featTip}:app.txt`]).stdout.trim(),
        "the merged tree carries the sidequest's app.txt",
      );
      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/feat"]).status,
        0,
        "the folded sidequest stream ref is deleted under lease",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes every owned sidequest in one batch, auto-refreshing co-based entries so both prune", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start1 = await r.runSd(["sidequest", "start", "feat1", "-o", "alice", "-r", root]);
      assert.equal(start1.status, 0, `start feat1 failed: ${start1.stderr || start1.stdout}`);
      const sq1 = (/* SAFETY: asserted as { data: Array<{ name?: string; path?: string }> }. */ JSON.parse(start1.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat1")!.path!;
      const start2 = await r.runSd(["sidequest", "start", "feat2", "-o", "alice", "-r", root]);
      assert.equal(start2.status, 0, `start feat2 failed: ${start2.stderr || start2.stdout}`);
      const sq2 = (/* SAFETY: asserted as { data: Array<{ name?: string; path?: string }> }. */ JSON.parse(start2.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat2")!.path!;

      // Distinct files so the two co-based sidequests fold without conflict. Both
      // fork from the same origin tip, so finishing the first advances origin and
      // makes the second stale: the batch must refresh the second before folding.
      fs.writeFileSync(path.join(sq1, "f1.txt"), "one\n");
      assert.equal((await r.runSdIn(sq1, ["submit", "-d", "feat1 work"])).status, 0, "submit feat1");
      fs.writeFileSync(path.join(sq2, "f2.txt"), "two\n");
      assert.equal((await r.runSdIn(sq2, ["submit", "-d", "feat2 work"])).status, 0, "submit feat2");

      const finish = await r.runSd(["sidequest", "finish", "-o", "alice"]);
      assert.equal(finish.status, 0, `batch finish failed: ${finish.stderr || finish.stdout}`);
      const receipts = (/* SAFETY: asserted as { data: Array<{ status?: string; name?: string; cleanup?: string; receipt?: { mergeCommit?: string } }>; }. */ JSON.parse(finish.stdout) as {
        data: Array<{ status?: string; name?: string; cleanup?: string; receipt?: { mergeCommit?: string } }>;
      }).data;
      assert.equal(receipts.length, 2, "batch finish returns a per-item receipt for each owned sidequest");
      const byName = new Map(receipts.map((rc) => [rc.name, rc]));
      for (const name of ["feat1", "feat2"]) {
        const rc = byName.get(name);
        assert.ok(rc, `${name} has a receipt`);
        assert.equal(rc!.status, "finished", `${name} reports finished`);
        assert.equal(rc!.cleanup, "pruned", `${name} is pruned`);
        assert.ok(
          rc!.receipt && isRuntimeString(rc!.receipt.mergeCommit) && rc!.receipt.mergeCommit.length > 0,
          `${name} carries a merge-commit receipt`,
        );
      }

      assert.ok(!fs.existsSync(sq1), "feat1 worktree dir removed");
      assert.ok(!fs.existsSync(sq2), "feat2 worktree dir removed");
      for (const stream of ["feat1", "feat2"]) {
        assert.notEqual(
          r.runGit(["rev-parse", "--verify", "--quiet", `refs/sd/streams/${stream}`]).status,
          0,
          `${stream} stream ref deleted`,
        );
      }
      const mainTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(r.runGit(["show", `${mainTip}:f1.txt`]).stdout, "one\n", "feat1's file folded into main");
      assert.equal(r.runGit(["show", `${mainTip}:f2.txt`]).stdout, "two\n", "feat2's file folded into main");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("in a batch finish, a co-based sidequest whose refresh conflicts yields a needs-refresh receipt and survives", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start1 = await r.runSd(["sidequest", "start", "feat1", "-o", "bob", "-r", root]);
      assert.equal(start1.status, 0, `start feat1 failed: ${start1.stderr || start1.stdout}`);
      const sq1 = (/* SAFETY: asserted as { data: Array<{ name?: string; path?: string }> }. */ JSON.parse(start1.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat1")!.path!;
      const start2 = await r.runSd(["sidequest", "start", "feat2", "-o", "bob", "-r", root]);
      assert.equal(start2.status, 0, `start feat2 failed: ${start2.stderr || start2.stdout}`);
      const sq2 = (/* SAFETY: asserted as { data: Array<{ name?: string; path?: string }> }. */ JSON.parse(start2.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat2")!.path!;

      // Both edit the SAME file: finishing feat1 advances origin, and refreshing
      // feat2 onto that advanced origin conflicts.
      fs.writeFileSync(path.join(sq1, "app.txt"), "from-feat1\n");
      assert.equal((await r.runSdIn(sq1, ["submit", "-d", "feat1 work"])).status, 0, "submit feat1");
      fs.writeFileSync(path.join(sq2, "app.txt"), "from-feat2\n");
      assert.equal((await r.runSdIn(sq2, ["submit", "-d", "feat2 work"])).status, 0, "submit feat2");

      const finish = await r.runSd(["sidequest", "finish", "-o", "bob"]);
      assert.equal(finish.status, 0, `batch finish failed: ${finish.stderr || finish.stdout}`);
      const receipts = (/* SAFETY: asserted as { data: Array<{ status?: string; name?: string; cleanup?: string; conflicts?: Array<{ path?: string }> }>; }. */ JSON.parse(finish.stdout) as {
        data: Array<{ status?: string; name?: string; cleanup?: string; conflicts?: Array<{ path?: string }> }>;
      }).data;
      const byName = new Map(receipts.map((rc) => [rc.name, rc]));

      const rc1 = byName.get("feat1");
      assert.ok(rc1, "feat1 has a receipt");
      assert.equal(rc1!.status, "finished", "feat1 folds first and finishes");
      assert.equal(rc1!.cleanup, "pruned", "feat1 is pruned");
      assert.ok(!fs.existsSync(sq1), "feat1 worktree dir removed");

      const rc2 = byName.get("feat2");
      assert.ok(rc2, "feat2 has a receipt");
      assert.equal(rc2!.status, "needs-refresh", "feat2's conflicting refresh yields a needs-refresh receipt");
      assert.ok(Array.isArray(rc2!.conflicts) && rc2!.conflicts.some((c) => c.path === "app.txt"), "the receipt lists the conflicted path");
      assert.ok(fs.existsSync(sq2), "feat2 worktree survives for the user to resolve");
      assert.equal(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/feat2"]).status,
        0,
        "feat2 stream ref survives the conflicting refresh",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses stream switches from inside a sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      assert.ok(sqPath && fs.existsSync(sqPath), "sidequest worktree dir exists on disk");

      const list = await r.runSdIn(sqPath, ["stream"]);
      assert.equal(list.status, 0, `bare stream listing from inside the sidequest failed: ${list.stderr || list.stdout}`);

      const rebind = await r.runSdIn(sqPath, ["stream", "switch", "feat"]);
      assert.equal(rebind.status, 0, `re-running the bound stream failed: ${rebind.stderr || rebind.stdout}`);

      const switched = await r.runSdIn(sqPath, ["stream", "create", "other"]);
      assert.notEqual(switched.status, 0, "creating or switching away from the bound stream inside the sidequest is refused");
      const err = /* SAFETY: asserted as string. */ JSON.parse(switched.stdout).error as string;
      assert.match(err, /sidequest\s+feat/i, "the refusal names the sidequest");
      assert.match(err, /bound stream|switch(?:ing)? away/i, "the refusal mentions the bound stream or switching away");

      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/other"]).status,
        0,
        "the attempted switch does not create a new stream ref",
      );

      const after = await r.runSdIn(sqPath, ["stream"]);
      assert.equal(after.status, 0, `stream listing after refusal failed: ${after.stderr || after.stdout}`);
      const current = (/* SAFETY: asserted as { data: Array<{ name?: string; current?: boolean }> }. */ JSON.parse(after.stdout) as { data: Array<{ name?: string; current?: boolean }> }).data.find(
        (d) => d.name === "feat",
      );
      assert.ok(current, "the feat record remains listed");
      assert.equal(current!.current, true, "the feat record is still current");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });


  it("sidequest start from stream inherits PR binding and refuses finish", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remoteRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-remote-")));
    const remote = path.join(remoteRoot, "remote.git");
    try {
      fs.mkdirSync(remote, { recursive: true });
      fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0, "seed push failed");

      await r.runSd(["stream", "create", "review"]);
      await r.open("edit", ["app.txt"], { content: "review work\n" });
      await r.runSd(["submit", "-d", "review step"]);
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      const reviewTip = r.runGit(["rev-parse", "refs/sd/streams/review"]).stdout.trim();
      await r.runSd(["stream", "switch", "default"]);

      const start = await r.runSd(["sidequest", "start", "pr-review", "-e", "review", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const entry = readSidequestRegistryEntry(r, "pr-review");
      assert.equal(entry.stream, "review", "the sidequest reuses the bound review stream");
      assert.equal(entry.state, "published", "the sidequest enters published state");
      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/pr-review"]).status,
        0,
        "start -e does not mint an unbound child stream",
      );

      const sqStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(sqStatus.status, 0, `status inside published sidequest failed: ${sqStatus.stderr || sqStatus.stdout}`);
      const summary = (/* SAFETY: asserted as { data: { summary: { stream?: string; remoteBranch?: string; pr?: { sourceRef?: string } } } }. */ JSON.parse(sqStatus.stdout) as { data: { summary: { stream?: string; remoteBranch?: string; pr?: { sourceRef?: string } } } }).data.summary;
      assert.equal(summary.stream, "review", "the sidequest worktree stays on the review stream");
      assert.equal(summary.remoteBranch, "review", "the inherited stream binding is visible inside the sidequest");
      assert.equal(summary.pr?.sourceRef, "refs/heads/review", "the inherited PR anchors remain attached to the stream");
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), reviewTip, "the sidequest checks out the inherited stream tip");

      const finish = await r.runSd(["sidequest", "finish", "pr-review"]);
      assert.notEqual(finish.status, 0, "finish is refused for a PR-backed sidequest");
      assert.match(JSON.parse(finish.stdout).error, /published|pr-backed|close/i, "the refusal points at the PR-backed lifecycle");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(remoteRoot, { recursive: true, force: true });
    }
  });


  it("bound sd sync adopts remote review changes before publishing local fixes", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      await r.runSd(["stream", "create", "review"]);
      await r.open("edit", ["app.txt"], { content: "review base\n" });
      await r.runSd(["submit", "-d", "review base"]);
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      await r.runSd(["stream", "switch", "default"]);
      const start = await r.runSd(["sidequest", "start", "pr-review", "-e", "review", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const adoptedTip = advanceRemoteBranch(remote, "review", "REMOTE 1\n");
      const adopt = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(adopt.status, 0, `sd sync failed: ${adopt.stderr || adopt.stdout}`);
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), adoptedTip, "sync adopts the advanced remote tip first");

      fs.writeFileSync(path.join(sqPath, "app.txt"), "LOCAL 2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local fix"])).status, 0, "submit local fix in sidequest");
      const localTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const pushed = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(pushed.status, 0, `pushing sd sync failed: ${pushed.stderr || pushed.stdout}`);
      assert.equal(remoteTip(r, "review"), localTip, "sync pushes the local fix after adoption");
      const streams = /* SAFETY: asserted as { streams: Record<string, { lastPushedTip?: string; pr?: { lastSeenRemoteTip?: string } }>; }. */ JSON.parse(fs.readFileSync(path.join(r.cwd, ".sd", "streams.json"), "utf8")) as {
        streams: Record<string, { lastPushedTip?: string; pr?: { lastSeenRemoteTip?: string } }>;
      };
      assert.equal(streams.streams.review?.lastPushedTip, localTip, "sync advances lastPushedTip after push");
      assert.equal(streams.streams.review?.pr?.lastSeenRemoteTip, localTip, "sync advances lastSeenRemoteTip after push");

      const adoptedAgain = advanceRemoteBranch(remote, "review", "REMOTE 3\n");
      const adoptAgain = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(adoptAgain.status, 0, `follow-up sd sync failed: ${adoptAgain.stderr || adoptAgain.stdout}`);
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), adoptedAgain, "sync re-adopts remote movement before the next local fix");

      fs.writeFileSync(path.join(sqPath, "app.txt"), "LOCAL 4\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local fix 2"])).status, 0, "submit second local fix in sidequest");
      const pushedDirectly = await r.runSdIn(sqPath, ["push"]);
      assert.equal(pushedDirectly.status, 0, "published sidequest raw push should also succeed");
      const finalTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(remoteTip(r, "review"), finalTip, "argumentless push publishes the current sidequest tip to review");
      const directStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(directStatus.status, 0, `status after direct push failed: ${directStatus.stderr || directStatus.stdout}`);
      const directSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string } } }. */ JSON.parse(directStatus.stdout) as { data: { summary: { remoteBranch?: string } } }).data.summary;
      assert.equal(directSummary.remoteBranch, "review", "direct push leaves the review binding visible");

      const syncAgain = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(syncAgain.status, 0, `follow-up sd sync failed: ${syncAgain.stderr || syncAgain.stdout}`);
      const afterFollowUp = /* SAFETY: asserted as { streams: Record<string, { lastPushedTip?: string; pr?: { lastSeenRemoteTip?: string } }>; }. */ JSON.parse(fs.readFileSync(path.join(r.cwd, ".sd", "streams.json"), "utf8")) as {
        streams: Record<string, { lastPushedTip?: string; pr?: { lastSeenRemoteTip?: string } }>;
      };
      assert.equal(remoteTip(r, "review"), finalTip, "sync lands the later local fix after re-adopting remote state");
      assert.equal(afterFollowUp.streams.review?.lastPushedTip, finalTip, "sync refreshes lastPushedTip on the follow-up push");
      assert.equal(afterFollowUp.streams.review?.pr?.lastSeenRemoteTip, finalTip, "sync refreshes lastSeenRemoteTip on the follow-up push");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("bound sd sync retries remote contention and publishes one reconciled tip", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      await r.runSd(["stream", "create", "review"]);
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      await r.runSd(["stream", "switch", "default"]);
      const start = await r.runSd(["sidequest", "start", "pr-review", "-e", "review", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "local.txt"), "local fix\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local fix"])).status, 0, "submit local fix");
      const remoteAdvanced = advanceRemoteBranch(remote, "review", "remote fix\n");
      testGitBackend.rejectNextPushes(remote, "review", 2);

      const sync = await r.runSdIn(sqPath, ["sync"]);
      const head = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const streamTip = r.runGit(["rev-parse", "refs/sd/streams/review"]).stdout.trim();
      const streams = /* SAFETY: asserted as { streams: Record<string, { lastPushedTip?: string; pr?: { sourceRef?: string; lastSeenRemoteTip?: string } }>; }. */ JSON.parse(fs.readFileSync(path.join(r.cwd, ".sd", "streams.json"), "utf8")) as {
        streams: Record<string, { lastPushedTip?: string; pr?: { sourceRef?: string; lastSeenRemoteTip?: string } }>;
      };
      const sidequest = readSidequestRegistryEntry(r, "pr-review");
      assert.deepEqual(
        {
          status: sync.status,
          remoteContainsPriorAdvance: r.runGit(["merge-base", "--is-ancestor", remoteAdvanced, head]).status === 0,
          remoteTip: remoteTip(r, "review"),
          head,
          streamTip,
          lastPushedTip: streams.streams.review?.lastPushedTip,
          sourceRef: streams.streams.review?.pr?.sourceRef,
          lastSeenRemoteTip: streams.streams.review?.pr?.lastSeenRemoteTip,
          sidequestState: sidequest.state,
        },
        {
          status: 0,
          remoteContainsPriorAdvance: true,
          remoteTip: head,
          head,
          streamTip: head,
          lastPushedTip: head,
          sourceRef: "refs/heads/review",
          lastSeenRemoteTip: head,
          sidequestState: "published",
        },
        `sd sync should reconcile and publish after contention: ${sync.stderr || sync.stdout}`,
      );
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("bound sd sync records inbound conflicts and does not push", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      await r.runSd(["stream", "create", "review"]);
      await r.open("edit", ["app.txt"], { content: "review base\n" });
      await r.runSd(["submit", "-d", "review base"]);
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      await r.runSd(["stream", "switch", "default"]);
      const start = await r.runSd(["sidequest", "start", "pr-review", "-e", "review", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const remoteAdvanced = advanceRemoteBranch(remote, "review", "REMOTE CONFLICT\n");
      fs.writeFileSync(path.join(sqPath, "app.txt"), "LOCAL CONFLICT\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local conflict"])).status, 0, "submit local conflict in sidequest");

      const sync = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(sync.status, 0, `conflicted sd sync should record, not hard-fail: ${sync.stderr || sync.stdout}`);
      const syncData = /* SAFETY: asserted as { data: Array<{ status?: string; conflicts?: number; path?: string }>; }. */ JSON.parse(sync.stdout) as {
        data: Array<{ status?: string; conflicts?: number; path?: string }>;
      };
      assert.equal(syncData.data[0]?.status, "conflicted", "sync reports conflicted when inbound review changes collide");
      assert.equal(syncData.data[0]?.conflicts, 1, "sync reports one conflict");
      assert.ok(
        syncData.data.some((conflict) => conflict.path === "app.txt" && conflict.status === "unresolved"),
        "sync names the conflicted path",
      );
      assert.equal(remoteTip(r, "review"), remoteAdvanced, "no push occurs while inbound conflicts are unresolved");
      const conflicts = /* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse((await r.runSdIn(sqPath, ["conflicts"])).stdout) as { data: Array<{ path?: string }> };
      assert.equal(conflicts.data[0]?.path, "app.txt", "the sidequest carries the inbound conflict state");

      assert.equal((await r.runSdIn(sqPath, ["resolve", "app.txt", "-a", "review"])).status, 0, "resolve keeps the local side");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "merge review"])).status, 0, "submit finalizes the conflict merge");
      const mergedTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const resumed = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(resumed.status, 0, `resumed sd sync failed: ${resumed.stderr || resumed.stdout}`);
      assert.equal(remoteTip(r, "review"), mergedTip, "re-running sync after resolution completes the push half");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sd sidequest sync is removed in favor of bound sd sync", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      const start = await r.runSd([ "sidequest", "start", "pr-review", "-r", root, "-s", "off" ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "published review\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "published review"])).status, 0, "submit in sidequest");
      const pushed = await r.runSdIn(sqPath, ["push", "review"]);
      assert.equal(pushed.status, 0, `sd push review failed: ${pushed.stderr || pushed.stdout}`);

      const removed = await r.runSd(["sidequest", "sync", "pr-review"]);
      const response = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(removed.stdout) as { error?: string; hint?: string };
      assert.ok(
        removed.status !== 0 &&
          /unknown sidequest sync/i.test(response.error ?? "") &&
          /\bsd sync\b.*bound sidequests/i.test(response.hint ?? ""),
        "unknown sidequest sync and hint uses sd sync",
      );
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sidequest status reports observable review state and close retires a published sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "review change\n");
      assert.equal((await r.runSd(["submit", "-d", "review work"])).status, 0, "submit review work");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");

      const sourceTip = remoteTip(r, "review");
      const start = await r.runSd(["sidequest", "start", "pr-review", "-e", "review"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      const sidequestStatus = await r.runSd(["sidequest", "status", "pr-review"]);
      assert.equal(sidequestStatus.status, 0, `sidequest status failed: ${sidequestStatus.stderr || sidequestStatus.stdout}`);
      const statusRecord = /* SAFETY: asserted as { state?: string; prBacked?: boolean; localTip?: string; remoteTip?: string; drift?: string; outcome?: string; pr?: { sourceRef?: string; targetRef?: string }; }. */ JSON.parse(sidequestStatus.stdout).data[0] as {
        state?: string;
        prBacked?: boolean;
        localTip?: string;
        remoteTip?: string;
        drift?: string;
        outcome?: string;
        pr?: { sourceRef?: string; targetRef?: string };
      };
      assert.equal(statusRecord.state, "published", "status reports the published lifecycle state");
      assert.equal(statusRecord.prBacked, true, "status reports that the sidequest is PR-backed");
      assert.equal(statusRecord.localTip, sourceTip, "status reports the local stream tip");
      assert.equal(statusRecord.remoteTip, sourceTip, "status reports the remote review tip");
      assert.equal(statusRecord.drift, "up-to-date", "status reports no local/remote drift before close");
      assert.equal(statusRecord.pr?.sourceRef, "refs/heads/review", "status surfaces the bound review ref");
      assert.equal(statusRecord.pr?.targetRef, "refs/heads/main", "status surfaces the bound target ref");
      assert.deepEqual(
        Object.keys(statusRecord).sort(),
        ["drift", "localTip", "name", "path", "pr", "prBacked", "remote", "remoteBranch", "remoteTip", "state", "stream"].sort(),
        "status reports only observable sidequest and review-branch fields",
      );

      const closed = await r.runSd(["sidequest", "close", "pr-review"]);
      assert.equal(closed.status, 0, `close failed: ${closed.stderr || closed.stdout}`);
      const closeRecord = /* SAFETY: asserted as { status?: string; outcome?: string; cleanup?: string; receipt?: { outcome?: string; verifiedBy?: string; sourceTip?: string; targetRef?: string; }; }. */ JSON.parse(closed.stdout).data[0] as {
        status?: string;
        outcome?: string;
        cleanup?: string;
        receipt?: {
          outcome?: string;
          verifiedBy?: string;
          sourceTip?: string;
          targetRef?: string;
        };
      };
      assert.equal(closeRecord.status, "retired", "close reports that the published sidequest was retired");
      assert.ok(closeRecord.cleanup === "pruned" || closeRecord.cleanup === "orphaned", "close reports how the sidequest cleanup completed");
      assert.equal(closeRecord.receipt?.sourceTip, sourceTip, "receipt carries the last review tip");
      assert.equal(closeRecord.receipt?.targetRef, "refs/heads/main", "receipt records the target ref anchor");
      assert.deepEqual(
        Object.keys(closeRecord).sort(),
        ["cleanup", "name", "reason", "receipt", "status", "stream"].sort(),
        "close reports one retirement status without a duplicate outcome field",
      );
      assert.deepEqual(
        Object.keys(closeRecord.receipt ?? {}).sort(),
        ["drift", "pr", "remote", "remoteTip", "sourceRef", "sourceTip", "targetRef"].sort(),
        "close receipt carries review anchors without fake completion verification",
      );
      assert.equal(r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/review"]).status, 1, "close prunes the published review stream ref");
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sd sync pulls and pushes the bound sidequest branch", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "local push\n");
      const submit = await r.runSdIn(sqPath, ["submit", "-d", "local push"]);
      assert.equal(submit.status, 0, `submit in sidequest failed: ${submit.stderr || submit.stdout}`);
      const pushed = await r.runSdIn(sqPath, ["push", "review"]);
      assert.equal(pushed.status, 0, `sd push review failed: ${pushed.stderr || pushed.stdout}`);

      const advancedTip = advanceRemoteBranch(remote, "review", "remote pull\n");
      const sync = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(sync.status, 0, "sync adopts remote review then publishes local review tip");
      assert.equal(
        r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(),
        advancedTip,
        "sync adopts the remote review tip",
      );

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status in sidequest failed: ${status.stderr || status.stdout}`);
      const summary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string } } }. */ JSON.parse(status.stdout) as { data: { summary: { remoteBranch?: string } } }).data.summary;
      assert.equal(summary.remoteBranch, "review", "sync preserves the review binding");

      fs.writeFileSync(path.join(sqPath, "app.txt"), "local follow-up\n");
      const followUp = await r.runSdIn(sqPath, ["submit", "-d", "local follow-up"]);
      assert.equal(followUp.status, 0, `submit follow-up in sidequest failed: ${followUp.stderr || followUp.stdout}`);
      const localTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const remoteBeforePreview = remoteTip(r, "review");
      const preview = await r.runSdIn(sqPath, ["sync", "-n"]);
      const previewRecord = (/* SAFETY: asserted as { data: Array<{ status?: string; stream?: string; ahead?: number; behind?: number; text?: string }>; }. */ JSON.parse(preview.stdout) as {
        data: Array<{ status?: string; stream?: string; ahead?: number; behind?: number; text?: string }>;
      }).data[0];
      assert.deepEqual(
        {
          exit: preview.status,
          status: previewRecord?.status,
          stream: previewRecord?.stream,
          ahead: previewRecord?.ahead,
          behind: previewRecord?.behind,
          remoteTip: remoteTip(r, "review"),
        },
        {
          exit: 0,
          status: "preview",
          stream: "feat",
          ahead: 1,
          behind: 0,
          remoteTip: remoteBeforePreview,
        },
        `sync preview should describe the pending publish without mutation: ${preview.stderr || preview.stdout}`,
      );

      const syncPush = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(syncPush.status, 0, `follow-up sd sync failed: ${syncPush.stderr || syncPush.stdout}`);
      assert.equal(remoteTip(r, "review"), localTip, "sync pushes the local review tip");
    } finally {
      await r.runSd(["sidequest", "abandon", "feat", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("conflicted sidequest sync publishes its bound branch after continue", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal(r.runGit(["remote", "add", "upstream", remote]).status, 0, "upstream remote add failed");

      const start = await r.runSd(["sidequest", "start", "feat", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "initial review\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "initial review"])).status, 0, "submit initial review");
      const published = await r.runSdIn(sqPath, ["push", "review", "-r", "upstream"]);
      assert.equal(published.status, 0, `publish review failed: ${published.stderr || published.stdout}`);

      const beforeStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(beforeStatus.status, 0, `status before sync failed: ${beforeStatus.stderr || beforeStatus.stdout}`);
      const beforeSummary = (/* SAFETY: asserted as { data: { summary: { stream?: string; remote?: string; remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(beforeStatus.stdout) as {
        data: { summary: { stream?: string; remote?: string; remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      const originalTarget = {
        stream: beforeSummary.stream,
        remote: beforeSummary.remote,
        sourceRef: beforeSummary.pr?.sourceRef,
        targetRef: beforeSummary.pr?.targetRef,
      };
      rewriteSidequestRegistryEntry(r, "feat", { state: "active" });

      fs.writeFileSync(path.join(sqPath, "app.txt"), "local review\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local review"])).status, 0, "submit local review");
      const remoteAdvanced = advanceRemoteBranch(remote, "review", "remote review\n");
      const sync = await r.runSdIn(sqPath, ["sync"]);
      assert.equal(sync.status, 0, `conflicted sync should record, not hard-fail: ${sync.stderr || sync.stdout}`);
      const syncData = /* SAFETY: asserted as { data: Array<{ status?: string; conflicts?: number; path?: string }>; }. */ JSON.parse(sync.stdout) as {
        data: Array<{ status?: string; conflicts?: number; path?: string }>;
      };
      assert.equal(syncData.data[0]?.status, "conflicted", "sync reports conflicted");
      assert.equal(syncData.data[0]?.conflicts, 1, "sync reports one conflict");
      assert.ok(
        syncData.data.some((conflict) => conflict.path === "app.txt" && conflict.status === "unresolved"),
        "sync records app.txt as unresolved",
      );
      assert.equal(remoteTip(r, "review"), remoteAdvanced, "conflicted sync does not push");

      const resolved = await r.runSdIn(sqPath, ["resolve", "app.txt", "-a", "upstream/review"]);
      assert.equal(resolved.status, 0, `resolve failed: ${resolved.stderr || resolved.stdout}`);
      const continued = await r.runSdIn(sqPath, ["continue"]);
      assert.equal(continued.status, 0, `continue failed: ${continued.stderr || continued.stdout}`);
      const continuedData = /* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(continued.stdout) as { data: Array<JsonObject> };
      assert.match(JSON.stringify(continuedData.data[0] ?? {}), /synced|pushed/i, "continue reports synced/pushed");

      const mergedTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(remoteTip(r, "review"), mergedTip, "continue publishes resolved merge to review");
      assert.equal(
        readSidequestRegistryEntry(r, "feat").state,
        "published",
        "successful sync continuation restores the published lifecycle after an interrupted transition",
      );

      const reworded = await r.runSdIn(sqPath, ["reword", "HEAD", "-d", "rewritten merge"]);
      assert.equal(reworded.status, 0, `reword after continue failed: ${reworded.stderr || reworded.stdout}`);
      const rewrittenTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const rewrittenPush = await r.runSdIn(sqPath, ["push"]);
      assert.equal(
        rewrittenPush.status,
        0,
        `reworded merge pushes through force-with-lease and status observation advances: ${rewrittenPush.stderr || rewrittenPush.stdout}`,
      );
      assert.equal(remoteTip(r, "review"), rewrittenTip, "reworded merge pushes through force-with-lease");

      const afterStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(afterStatus.status, 0, `status after continue failed: ${afterStatus.stderr || afterStatus.stdout}`);
      const afterSummary = (/* SAFETY: asserted as { data: { summary: { stream?: string; remote?: string; remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string; lastSeenRemoteTip?: string }; }; }; }. */ JSON.parse(afterStatus.stdout) as {
        data: {
          summary: {
            stream?: string;
            remote?: string;
            remoteBranch?: string;
            pr?: { sourceRef?: string; targetRef?: string; lastSeenRemoteTip?: string };
          };
        };
      }).data.summary;
      assert.equal(afterSummary.remoteBranch, "review", "status preserves the review binding");
      assert.equal(afterSummary.pr?.lastSeenRemoteTip, rewrittenTip, "status observation advances to the rewritten merge tip");
      assert.deepEqual(
        {
          stream: afterSummary.stream,
          remote: afterSummary.remote,
          sourceRef: afterSummary.pr?.sourceRef,
          targetRef: afterSummary.pr?.targetRef,
        },
        originalTarget,
        "status preserves the original target metadata",
      );
    } finally {
      await r.runSd(["sidequest", "abandon", "feat", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("refuses sd sync from inside an unbound active sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const sync = await r.runSdIn(sqPath, ["sync"]);
      assert.notEqual(sync.status, 0, "sd sync should be refused from an unbound active sidequest");
      const refusal = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(sync.stdout) as { error?: string; hint?: string };
      assert.match(JSON.stringify(refusal), /sd push <branch>/i, "sync refusal guides binding through sd push <branch>");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("explicit push from a sidequest establishes its stream binding", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "local push\n");
      const submit = await r.runSdIn(sqPath, ["submit", "-d", "local push"]);
      assert.equal(submit.status, 0, `submit in sidequest failed: ${submit.stderr || submit.stdout}`);

      const pushed = await r.runSdIn(sqPath, ["push", "review"]);
      assert.equal(pushed.status, 0, "sd push review should succeed inside the sidequest");
      const localTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(remoteTip(r, "review"), localTip, "explicit push publishes the current sidequest tip to review");

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status in sidequest failed: ${status.stderr || status.stdout}`);
      const summary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string } } }. */ JSON.parse(status.stdout) as { data: { summary: { remoteBranch?: string } } }).data.summary;
      assert.equal(summary.remoteBranch, "review", "status exposes the established review binding");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("pushing a sidequest publishes it and prevents local finish", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "published sidequest\n");
      const submit = await r.runSdIn(sqPath, ["submit", "-d", "published sidequest"]);
      assert.equal(submit.status, 0, `submit in sidequest failed: ${submit.stderr || submit.stdout}`);

      const pushed = await r.runSdIn(sqPath, ["push", "review"]);
      assert.equal(pushed.status, 0, `sd push review failed: ${pushed.stderr || pushed.stdout}`);
      const localTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(remoteTip(r, "review"), localTip, "remote review contains the sidequest tip");

      const status = await r.runSd(["sidequest", "status", "feat"]);
      assert.equal(status.status, 0, `sidequest status failed: ${status.stderr || status.stdout}`);
      const statusRecord = /* SAFETY: asserted as { state?: string }. */ JSON.parse(status.stdout).data[0] as { state?: string };
      assert.equal(statusRecord.state, "published", "sidequest state becomes published and finish refuses");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish refuses published sidequests");
      assert.match(JSON.parse(finish.stdout).error, /published|remote|review/i, "finish explains the published lifecycle");
    } finally {
      await r.runSd(["sidequest", "abandon", "feat", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("refuses to finish a sidequest with raw uncommitted edits not yet discovered by sd", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "raw uncommitted\n");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish refuses over undiscovered uncommitted work");
      assert.match(JSON.parse(finish.stdout).error, /uncommitted|unfinished|dirty/i, "the refusal explains the dirty sidequest");
      assert.equal(
        fs.readFileSync(path.join(sqPath, "app.txt"), "utf8"),
        "raw uncommitted\n",
        "the raw edit is preserved, not silently discarded",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("prints a sidequest's worktree path with 'sidequest path' (the cd helper)", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const got = await r.runSd(["sidequest", "path", "feat"]);
      assert.equal(got.status, 0, `path failed: ${got.stderr || got.stdout}`);
      const rec = (/* SAFETY: asserted as { data: Array<{ name?: string; path?: string }> }. */ JSON.parse(got.stdout) as { data: Array<{ name?: string; path?: string }> }).data[0];
      assert.equal(rec.name, "feat", "path names the sidequest");
      assert.equal(rec.path, sqPath, "path returns the sidequest worktree absolute path");

      const missing = await r.runSd(["sidequest", "path", "nope"]);
      assert.notEqual(missing.status, 0, "path on an unknown sidequest fails");
      assert.match(JSON.parse(missing.stdout).error, /no such sidequest/i, "path explains the unknown name");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("status inside a live sidequest exposes the owning main repo", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status in sidequest failed: ${status.stderr || status.stdout}`);
      const summary = (/* SAFETY: asserted as { data: { summary: { repoRoot: string; mainRepo: Record<string, string | null> } }; }. */ JSON.parse(status.stdout) as {
        data: { summary: { repoRoot: string; mainRepo: Record<string, string | null> } };
      }).data.summary;

      assert.equal(summary.repoRoot, sqPath, "status keeps repoRoot as the inspected sidequest worktree");
      assert.equal(summary.mainRepo.root, r.cwd, "mainRepo root points at the origin worktree");
      assert.equal(summary.mainRepo.name, path.basename(r.cwd), "mainRepo name falls back to the origin root basename without a remote");
      assert.equal(summary.mainRepo.repository, null, "mainRepo repository is null without an origin remote");
      assert.equal(summary.mainRepo.remoteUrl, null, "mainRepo remoteUrl is null without an origin remote");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("reports how far the origin has advanced since the fork point via 'list' originAhead", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      assert.equal((await r.runSd(["sidequest", "start", "feat", "-r", root])).status, 0, "start");

      // Before the origin moves, the sidequest is level with its fork point.
      const list0 = /* SAFETY: asserted as { data: Array<{ name?: string; originAhead?: number }> }. */ JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string; originAhead?: number }> };
      const before = list0.data.find((d) => d.name === "feat")!;
      assert.equal(before.originAhead, 0, "originAhead is 0 before the origin advances");

      // Advance the origin (main) by two commits via plain git.
      r.externalCommit("other.txt", "x\n", "origin c2");
      r.externalCommit("other.txt", "y\n", "origin c3");

      const list1 = /* SAFETY: asserted as { data: Array<{ name?: string; originAhead?: number }> }. */ JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string; originAhead?: number }> };
      const after = list1.data.find((d) => d.name === "feat")!;
      assert.equal(after.originAhead, 2, "originAhead counts the commits the origin gained since the fork point");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("resolves a sidequest whose repoRoot is the same repo under a different path spelling", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      rewriteSidequestRegistryEntry(r, "feat", { repoRoot: path.join(r.cwd, ".") });

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, `refresh should find the aliased repoRoot: ${refresh.stderr || refresh.stdout}`);
      assert.equal(JSON.parse(refresh.stdout).data[0].status, "up-to-date", "refresh targets the sidequest in the same repo");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes the single sidequest of the current worktree when no name is given", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const mainBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const start = await r.runSd(["sidequest", "start", "solo", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "solo work"])).status, 0, "submit in sidequest");

      // No name: there is exactly one sidequest for this origin, so finish it.
      const finish = await r.runSd(["sidequest", "finish"]);
      assert.equal(finish.status, 0, `nameless finish failed: ${finish.stderr || finish.stdout}`);
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", "HEAD"]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "nameless finish builds the 2-parent merge");
      assert.ok(parents.includes(mainBefore), "the previous main tip is a parent");
      assert.ok(!fs.existsSync(sqPath), "the sidequest is pruned after a nameless finish");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses to finish when the origin worktree switched off the line the sidequest started on", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feat work"])).status, 0, "submit in sidequest");
      const featTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();

      // The origin worktree (where feat was started, on the default stream) is
      // switched to a different stream. feat must fold into its ORIGIN line, not
      // wherever the worktree wandered to.
      assert.equal((await r.runSd(["stream", "create", "other"])).status, 0, "origin switches to another stream");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish refuses once the origin moved off the start line");
      assert.match(JSON.parse(finish.stdout).error, /moved off|default|line|stream/i, "the refusal explains the moved origin");

      // feat is untouched: not folded into 'other', not pruned.
      assert.equal(r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim(), featTip, "the sidequest stream is intact");
      const list = /* SAFETY: asserted as { data: Array<{ name?: string }> }. */ JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string }> };
      assert.equal(list.data.filter((d) => d.name === "feat").length, 1, "the sidequest is still registered");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("emits conflicts as a nested array when refreshing a divergent sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      // The sidequest and the origin change the SAME line, so refresh conflicts.
      fs.writeFileSync(path.join(sqPath, "app.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest edit"])).status, 0, "submit in sidequest");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "origin\n");
      assert.equal((await r.runSd(["submit", "-d", "origin edit"])).status, 0, "origin advances on the same line");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish refuses before touching origin when refresh is required");

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, "a conflicted refresh records conflicts, it does not hard-fail");
      const d = /* SAFETY: asserted as { status: string; conflicts?: Array<{ path?: string }> }. */ JSON.parse(refresh.stdout).data[0] as { status: string; conflicts?: Array<{ path?: string }> };
      assert.equal(d.status, "conflicted", "status is conflicted");
      // OUTPUT.md s6: nest the conflict list, do not emit a kind-discriminated flat stream.
      assert.ok(Array.isArray(d.conflicts), "conflicts is a nested array");
      assert.ok(d.conflicts!.some((c) => c.path === "app.txt"), "the conflicted path is listed in the array");

      // The sidequest survives as active; resolve inside the sidequest, then continue.
      const listed = /* SAFETY: asserted as { data: Array<{ name?: string; state?: string }> }. */ JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string; state?: string }> };
      const entry = listed.data.find((x) => x.name === "feat");
      assert.ok(entry, "the sidequest is still registered after a conflicted refresh");
      assert.equal(entry!.state, "active", "the sidequest stays active");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refreshes a sidequest cleanly after origin advancement and updates its baseSha", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "side.txt"), "side\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "submit in sidequest");
      const beforeTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();

      r.externalCommit("origin.txt", "origin\n", "origin advance");
      const originTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
      const refreshed = /* SAFETY: asserted as { status?: string; name?: string; stream?: string }. */ JSON.parse(refresh.stdout).data[0] as { status?: string; name?: string; stream?: string };
      assert.equal(refreshed.status, "refreshed", "clean refresh reports refreshed");
      assert.equal(refreshed.name, "feat", "refresh names the sidequest");
      assert.equal(refreshed.stream, "feat", "refresh names the stream");

      const afterTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();
      assert.notEqual(afterTip, beforeTip, "refresh advances the sidequest stream tip");
      assert.equal(r.runGit(["show", `${afterTip}:side.txt`]).stdout, "side\n", "refresh preserves the sidequest work");
      assert.equal(r.runGit(["show", `${afterTip}:origin.txt`]).stdout, "origin\n", "refresh carries the origin change onto the sidequest tip");
      assert.equal(fs.readFileSync(path.join(sqPath, "side.txt"), "utf8"), "side\n", "refresh preserves the sidequest worktree file");
      assert.equal(fs.readFileSync(path.join(sqPath, "origin.txt"), "utf8"), "origin\n", "refresh updates the sidequest worktree with the origin change");

      const entry = readSidequestRegistryEntry(r, "feat");
      assert.equal(entry.baseSha, originTip, "refresh repins baseSha to the new origin tip");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("reports conflicts for a refresh and leaves the stream/base unchanged", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest edit"])).status, 0, "submit in sidequest");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "origin\n");
      assert.equal((await r.runSd(["submit", "-d", "origin edit"])).status, 0, "origin advances on the same line");

      const beforeTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();
      const beforeBase = readSidequestRegistryEntry(r, "feat").baseSha;

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
      const conflicted = /* SAFETY: asserted as { status?: string; conflicts?: Array<{ path?: string }> }. */ JSON.parse(refresh.stdout).data[0] as { status?: string; conflicts?: Array<{ path?: string }> };
      assert.equal(conflicted.status, "conflicted", "conflicting refresh reports conflicted");
      assert.deepEqual(conflicted.conflicts, [{ path: "app.txt" }], "conflicting refresh reports the conflicted path");

      const afterTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();
      assert.equal(afterTip, beforeTip, "conflicting refresh leaves the sidequest stream tip unchanged");
      const entry = readSidequestRegistryEntry(r, "feat");
      assert.equal(entry.baseSha, beforeBase, "conflicting refresh leaves baseSha unchanged");
      assert.equal(fs.existsSync(path.join(r.cwd, ".git", "rebase-merge")), false, "conflicting refresh aborts rebase state");
      assert.equal(fs.existsSync(path.join(r.cwd, ".git", "rebase-apply")), false, "conflicting refresh removes rebase-apply state");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refreshes the current sidequest when invoked without a name from inside the sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      r.externalCommit("origin.txt", "origin\n", "origin advance");
      const refresh = await r.runSdIn(sqPath, ["sidequest", "refresh"]);
      assert.equal(refresh.status, 0, `refresh from inside the sidequest failed: ${refresh.stderr || refresh.stdout}`);
      const refreshed = /* SAFETY: asserted as { status?: string; name?: string }. */ JSON.parse(refresh.stdout).data[0] as { status?: string; name?: string };
      assert.equal(refreshed.status, "refreshed", "nameless refresh reports refreshed");
      assert.equal(refreshed.name, "feat", "nameless refresh resolves the current sidequest");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("stores owners, reports lastActivity, and scopes list by owner", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const aliceStart = await r.runSd(["sidequest", "start", "feat", "-o", "alice", "-r", root]);
      assert.equal(aliceStart.status, 0, `start with owner failed: ${aliceStart.stderr || aliceStart.stdout}`);
      const aliceStarted = /* SAFETY: asserted as { data: Array<{ name?: string; owner?: string }> }. */ JSON.parse(aliceStart.stdout) as { data: Array<{ name?: string; owner?: string }> };
      const aliceEntry = aliceStarted.data.find((d) => d.name === "feat");
      assert.ok(aliceEntry, "start reports the started sidequest");
      assert.equal(aliceEntry!.owner, "alice", "start records the sidequest owner");

      const bobStart = await r.runSd(["sidequest", "start", "other", "-o", "bob", "-r", root]);
      assert.equal(bobStart.status, 0, `start for the second owner failed: ${bobStart.stderr || bobStart.stdout}`);

      const list = /* SAFETY: asserted as { data: Array<{ name?: string; owner?: string; lastActivity?: unknown }>; }. */ JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as {
        data: Array<{ name?: string; owner?: string; lastActivity?: unknown }>;
      };
      const listedFeat = list.data.find((d) => d.name === "feat");
      assert.ok(listedFeat, "list includes the alice-owned sidequest");
      assert.equal(listedFeat!.owner, "alice", "list reports the owner for the sidequest");
      assert.ok("lastActivity" in listedFeat!, "list reports a derived lastActivity");
      assert.ok(listedFeat!.lastActivity !== undefined, "lastActivity is populated");

      const scoped = /* SAFETY: asserted as { data: Array<{ name?: string; owner?: string }>; }. */ JSON.parse((await r.runSd(["sidequest", "list", "-o", "alice"])).stdout) as {
        data: Array<{ name?: string; owner?: string }>;
      };
      assert.ok(scoped.data.some((d) => d.name === "feat"), "owner-scoped list includes alice's sidequest");
      assert.ok(!scoped.data.some((d) => d.name === "other"), "owner-scoped list excludes bob's sidequest");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("bound pull reconciles the associated remote branch inside a sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "local push\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local push"])).status, 0, "submit in sidequest");
      const pushed = await r.runSdIn(sqPath, ["push", "review"]);
      assert.equal(pushed.status, 0, "sd push review should succeed inside the sidequest");

      const advancedTip = advanceRemoteBranch(remote, "review", "remote pull\n");
      const pulled = await r.runSdIn(sqPath, ["pull"]);
      assert.equal(pulled.status, 0, "sd pull should succeed for the bound review branch");
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), advancedTip, "pull reconciles the advanced review tip");

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status in sidequest failed: ${status.stderr || status.stdout}`);
      const summary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string } } }. */ JSON.parse(status.stdout) as { data: { summary: { remoteBranch?: string } } }).data.summary;
      assert.equal(summary.remoteBranch, "review", "status preserves the bound review branch");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("bound pull updates source observation without changing target metadata", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      const start = await r.runSd([ "sidequest", "start", "bound-review-observation", "-r", root, "-s", "off" ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "bound review\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "bound review"])).status, 0, "submit in sidequest");
      const pushed = await r.runSdIn(sqPath, ["push", "review", "-t", "topic"]);
      assert.equal(pushed.status, 0, `sd push review -t topic failed: ${pushed.stderr || pushed.stdout}`);

      const beforeStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(beforeStatus.status, 0, `status before pull failed: ${beforeStatus.stderr || beforeStatus.stdout}`);
      const beforeSummary = (/* SAFETY: asserted as { data: { summary: { pr?: { sourceRef?: string; targetRef?: string; targetSource?: string; lastSeenRemoteTip?: string; }; }; }; }. */ JSON.parse(beforeStatus.stdout) as {
        data: {
          summary: {
            pr?: {
              sourceRef?: string;
              targetRef?: string;
              targetSource?: string;
              lastSeenRemoteTip?: string;
            };
          };
        };
      }).data.summary;
      const beforePr = {
        sourceRef: beforeSummary.pr?.sourceRef,
        targetRef: beforeSummary.pr?.targetRef,
        targetSource: beforeSummary.pr?.targetSource,
        lastSeenRemoteTip: beforeSummary.pr?.lastSeenRemoteTip,
      };
      assert.equal(beforePr.sourceRef, "refs/heads/review", "status captures the review source ref");
      assert.equal(beforePr.targetRef, "refs/heads/topic", "status captures the explicit topic target ref");
      assert.equal(beforePr.targetSource, "explicit", "status captures explicit target provenance");

      const advancedTip = advanceRemoteBranch(remote, "review", "remote observation\n");
      const pulled = await r.runSdIn(sqPath, ["pull"]);
      assert.equal(pulled.status, 0, `argumentless bound pull failed: ${pulled.stderr || pulled.stdout}`);

      const afterStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(afterStatus.status, 0, `status after pull failed: ${afterStatus.stderr || afterStatus.stdout}`);
      const afterSummary = (/* SAFETY: asserted as { data: { summary: { pr?: { sourceRef?: string; targetRef?: string; targetSource?: string; lastSeenRemoteTip?: string; }; }; }; }. */ JSON.parse(afterStatus.stdout) as {
        data: {
          summary: {
            pr?: {
              sourceRef?: string;
              targetRef?: string;
              targetSource?: string;
              lastSeenRemoteTip?: string;
            };
          };
        };
      }).data.summary;
      const afterPr = {
        sourceRef: afterSummary.pr?.sourceRef,
        targetRef: afterSummary.pr?.targetRef,
        targetSource: afterSummary.pr?.targetSource,
        lastSeenRemoteTip: afterSummary.pr?.lastSeenRemoteTip,
      };
      assert.equal(afterPr.lastSeenRemoteTip, advancedTip, "lastSeenRemoteTip advances; explicit topic target and provenance remain");
      assert.equal(afterPr.sourceRef, beforePr.sourceRef, "sourceRef remains review");
      assert.equal(afterPr.targetRef, beforePr.targetRef, "targetRef remains topic");
      assert.equal(afterPr.targetSource, beforePr.targetSource, "targetSource remains explicit");
    } finally {
      await r.runSd([ "sidequest", "abandon", "bound-review-observation", "-f" ]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("bound sidequest pull uses its stored remote and accepts its bound branch explicitly", async () => {
    const r = new TestRepo({ seed: [[ "app.txt", "v1\n", "c1" ]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal(r.runGit(["remote", "add", "upstream", remote]).status, 0, "upstream remote add failed");

      const start = await r.runSd(["sidequest", "start", "bound-review", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "bound review\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "bound review"])).status, 0, "submit in sidequest");
      const pushed = await r.runSdIn(sqPath, ["push", "review", "-r", "upstream"]);
      assert.equal(pushed.status, 0, `sd push review -r upstream failed: ${pushed.stderr || pushed.stdout}`);

      const firstTip = advanceRemoteBranch(remote, "review", "upstream pull 1\n");
      const argumentless = await r.runSdIn(sqPath, ["pull"]);
      assert.equal(argumentless.status, 0, `argumentless upstream pull failed: ${argumentless.stderr || argumentless.stdout}`);
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), firstTip, "argumentless pull uses the stored upstream review branch");

      const secondTip = advanceRemoteBranch(remote, "review", "upstream pull 2\n");
      const explicit = await r.runSdIn(sqPath, ["pull", "review"]);
      assert.equal(explicit.status, 0, `explicit review pull failed: ${explicit.stderr || explicit.stdout}`);
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), secondTip, "explicit bound-branch pull uses the stored upstream remote");
    } finally {
      await r.runSd(["sidequest", "abandon", "bound-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("unbound sidequest pull reports the local lifecycle and executable next steps", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      const start = await r.runSd(["sidequest", "start", "local-pull", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      const streamRef = "refs/sd/streams/local-pull";
      const beforeStream = r.runGit(["rev-parse", streamRef]).stdout.trim();
      const beforeHead = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const beforeContent = fs.readFileSync(path.join(sqPath, "app.txt"), "utf8");
      const beforeRemoteRefs = r.runGit(["for-each-ref", "--format=%(refname) %(objectname)", "refs/remotes"]).stdout;

      for (const pullArgs of [["pull"], ["pull", "topic"]] as const) {
        const pulled = await r.runSdIn(sqPath, [...pullArgs]);
        assert.notEqual(pulled.status, 0, `${pullArgs.join(" ")} should be rejected for an unbound local sidequest`);
        const refusal = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(pulled.stdout) as { error?: string; hint?: string };
        assert.match(refusal.error ?? "", /unbound/i, `${pullArgs.join(" ")} error identifies the unbound lifecycle`);
        assert.match(refusal.error ?? "", /local sidequest/i, `${pullArgs.join(" ")} error identifies the local sidequest`);
        assert.match(refusal.hint ?? "", /\bsd push\s+\S+/i, `${pullArgs.join(" ")} hint names an executable push branch`);
        assert.match(refusal.hint ?? "", /\bsd sidequest refresh\b/i, `${pullArgs.join(" ")} hint names the local refresh workflow`);

        assert.equal(r.runGit(["rev-parse", streamRef]).stdout.trim(), beforeStream, `${pullArgs.join(" ")} leaves the stream ref unchanged`);
        assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), beforeHead, `${pullArgs.join(" ")} leaves HEAD unchanged`);
        assert.equal(fs.readFileSync(path.join(sqPath, "app.txt"), "utf8"), beforeContent, `${pullArgs.join(" ")} leaves the worktree unchanged`);
        assert.equal(
          r.runGit(["for-each-ref", "--format=%(refname) %(objectname)", "refs/remotes"]).stdout,
          beforeRemoteRefs,
          `${pullArgs.join(" ")} refuses before fetching`,
        );
      }
    } finally {
      await r.runSd(["sidequest", "abandon", "local-pull", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("PR-backed sidequest pulls its recorded target without changing the review binding", async () => {
    const r = new TestRepo({ seed: [[ "app.txt", "base\n", "c1" ]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      fs.writeFileSync(path.join(r.cwd, "review.txt"), "review\n");
      assert.equal((await r.runSd(["submit", "-d", "review work"])).status, 0, "submit review work");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd([
        "sidequest",
        "start",
        "pr-review",
        "-e",
        "review",
        "-r",
        root,
        "-s",
        "off",
      ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      advanceRemoteBranch(remote, "main", "target change\n");
      const pulled = await r.runSdIn(sqPath, ["pull", "main"]);
      assert.equal(pulled.status, 0, "sd pull main should succeed for the recorded PR target");
      assert.equal(fs.readFileSync(path.join(sqPath, "app.txt"), "utf8"), "target change\n", "target change is present after pull");
      assert.equal(fs.existsSync(path.join(sqPath, "review.txt")), true, "review change is preserved in the finalized merge");

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status in sidequest failed: ${status.stderr || status.stdout}`);
      const summary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(status.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      assert.equal(summary.remoteBranch, "review", "status preserves the review binding");
      assert.equal(summary.pr?.sourceRef, "refs/heads/review", "status preserves the review source ref");
      assert.equal(summary.pr?.targetRef, "refs/heads/main", "status preserves the recorded target ref");

      const mergedTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const pushed = await r.runSdIn(sqPath, ["push"]);
      assert.equal(pushed.status, 0, `argumentless push failed: ${pushed.stderr || pushed.stdout}`);
      assert.equal(remoteTip(r, "review"), mergedTip, "argumentless push publishes the merged tip to review");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("PR-target fast-forward preserves the review binding", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review at the common base");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd([
        "sidequest",
        "start",
        "pr-review",
        "-e",
        "review",
        "-r",
        root,
        "-s",
        "off",
      ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const targetTip = advanceRemoteBranch(remote, "main", "target change\n");
      const beforePreview = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const preview = await r.runSdIn(sqPath, ["pull", "main", "-n"]);
      const previewResult = (/* SAFETY: asserted as { data: Array<{ status?: string }> }. */ JSON.parse(preview.stdout) as { data: Array<{ status?: string }> }).data[0];
      assert.deepEqual(
        {
          exit: preview.status,
          status: previewResult?.status,
          head: r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(),
        },
        { exit: 0, status: "target-contained", head: beforePreview },
        `preview should report the real target-contained result without mutation: ${preview.stderr || preview.stdout}`,
      );

      const pulled = await r.runSdIn(sqPath, ["pull", "main"]);
      assert.equal(pulled.status, 0, `sd pull main failed: ${pulled.stderr || pulled.stdout}`);
      const pullResult = (/* SAFETY: asserted as { data: Array<{ status?: string }> }. */ JSON.parse(pulled.stdout) as { data: Array<{ status?: string }> }).data[0];
      assert.equal(pullResult?.status, "target-contained", "pull result status is target-contained");
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), targetTip, "pull fast-forwards to main");

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status in sidequest failed: ${status.stderr || status.stdout}`);
      const summary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(status.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      assert.equal(summary.remoteBranch, "review", "status preserves the review binding");
      assert.equal(summary.pr?.sourceRef, "refs/heads/review", "status preserves the review source ref");
      assert.equal(summary.pr?.targetRef, "refs/heads/main", "status preserves the main target ref");

      const pushed = await r.runSdIn(sqPath, ["push"]);
      assert.equal(pushed.status, 0, `argumentless push failed: ${pushed.stderr || pushed.stdout}`);
      assert.equal(remoteTip(r, "review"), targetTip, "argumentless push publishes the fast-forwarded tip to review");
    } finally {
      await r.runSd([ "sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("PR-target clean divergence finalizes without opening transaction files", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review at the common base");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd([
        "sidequest",
        "start",
        "pr-review",
        "-e",
        "review",
        "-r",
        root,
        "-s",
        "off",
      ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "local.txt"), "local\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local add"])).status, 0, "submit local add");
      const localTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const targetTip = advanceRemoteBranchWithFile(remote, "main", "remote.txt", "remote\n");

      const pulled = await r.runSdIn(sqPath, ["pull", "main"]);
      const head = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const parents = r.runGitIn(sqPath, ["rev-list", "--parents", "-n", "1", head]).stdout.trim().split(/\s+/).slice(1);
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ files?: unknown[] }> }; }. */ JSON.parse((await r.runSdIn(sqPath, ["opened"])).stdout) as {
        data: { changelists: Array<{ files?: unknown[] }> };
      };
      assert.deepEqual(
        {
          pullExit: pulled.status,
          headAdvanced: head !== localTip,
          parents: new Set(parents),
          targetContained: r.runGitIn(sqPath, ["merge-base", "--is-ancestor", targetTip, head]).status === 0,
          transactionExists: fs.existsSync(path.join(r.cwd, ".sd", "worktrees", path.basename(sqPath), "merge-transaction.json")),
          opened: opened.data.changelists.reduce((count, changelist) => count + (changelist.files?.length ?? 0), 0),
        },
        {
          pullExit: 0,
          headAdvanced: true,
          parents: new Set([localTip, targetTip]),
          targetContained: true,
          transactionExists: false,
          opened: 0,
        },
        `clean target pull must finalize instead of opening transaction files: ${pulled.stderr || pulled.stdout}`,
      );
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("forced PR-target clean divergence preserves unrelated opened work", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review at the common base");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd([
        "sidequest",
        "start",
        "pr-review",
        "-e",
        "review",
        "-r",
        root,
        "-s",
        "off",
      ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "local.txt"), "local\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local add"])).status, 0, "submit local add");
      const targetTip = advanceRemoteBranchWithFile(remote, "main", "remote.txt", "remote\n");
      fs.writeFileSync(path.join(sqPath, "app.txt"), "keep me\n");

      const pulled = await r.runSdIn(sqPath, ["pull", "main", "-f"]);
      const head = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ files?: unknown[] }> }; }. */ JSON.parse((await r.runSdIn(sqPath, ["opened"])).stdout) as {
        data: { changelists: Array<{ files?: unknown[] }> };
      };
      assert.deepEqual(
        {
          pullExit: pulled.status,
          targetContained: r.runGitIn(sqPath, ["merge-base", "--is-ancestor", targetTip, head]).status === 0,
          unrelatedContent: fs.readFileSync(path.join(sqPath, "app.txt"), "utf8"),
          opened: opened.data.changelists.reduce((count, changelist) => count + (changelist.files?.length ?? 0), 0),
        },
        {
          pullExit: 0,
          targetContained: true,
          unrelatedContent: "keep me\n",
          opened: 1,
        },
        `forced target pull must preserve unrelated opened work: ${pulled.stderr || pulled.stdout}`,
      );
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("PR-target conflict preserves the review binding through continue", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "review change\n");
      assert.equal((await r.runSd(["submit", "-d", "review change"])).status, 0, "submit review change");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd([
        "sidequest",
        "start",
        "pr-review",
        "-e",
        "review",
        "-r",
        root,
        "-s",
        "off",
      ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      advanceRemoteBranch(remote, "main", "main change\n");
      const pulled = await r.runSdIn(sqPath, ["pull", "main"]);
      assert.equal(pulled.status, 0, `conflicting sd pull main failed: ${pulled.stderr || pulled.stdout}`);
      const conflicts = /* SAFETY: asserted as { data: Array<{ path?: string }>; }. */ JSON.parse((await r.runSdIn(sqPath, ["conflicts"])).stdout) as {
        data: Array<{ path?: string }>;
      };
      assert.ok(conflicts.data.some((conflict) => conflict.path === "app.txt"), "sd conflicts records app.txt");

      const beforeResolveStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(beforeResolveStatus.status, 0, `status before resolution failed: ${beforeResolveStatus.stderr || beforeResolveStatus.stdout}`);
      const beforeResolveSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(beforeResolveStatus.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      assert.equal(beforeResolveSummary.remoteBranch, "review", "status preserves the review binding during conflict resolution");
      assert.equal(beforeResolveSummary.pr?.sourceRef, "refs/heads/review", "status preserves the review source ref during conflict resolution");
      assert.equal(beforeResolveSummary.pr?.targetRef, "refs/heads/main", "status preserves the main target ref during conflict resolution");

      const resolved = await r.runSdIn(sqPath, ["resolve", "app.txt", "-a", "origin/main"]);
      assert.equal(resolved.status, 0, `resolve failed: ${resolved.stderr || resolved.stdout}`);
      const continued = await r.runSdIn(sqPath, ["continue"]);
      assert.equal(continued.status, 0, `sd continue failed: ${continued.stderr || continued.stdout}`);

      const afterContinueStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(afterContinueStatus.status, 0, `status after continue failed: ${afterContinueStatus.stderr || afterContinueStatus.stdout}`);
      const afterContinueSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(afterContinueStatus.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      assert.equal(afterContinueSummary.remoteBranch, "review", "status preserves the review binding after continue");
      assert.equal(afterContinueSummary.pr?.sourceRef, "refs/heads/review", "status preserves the review source ref after continue");
      assert.equal(afterContinueSummary.pr?.targetRef, "refs/heads/main", "status preserves the main target ref after continue");

      const mergedTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const pushed = await r.runSdIn(sqPath, ["push"]);
      assert.equal(pushed.status, 0, `argumentless push failed: ${pushed.stderr || pushed.stdout}`);
      assert.equal(remoteTip(r, "review"), mergedTip, "argumentless push publishes the resolved tip to review");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("PR-backed sidequest rejects an unauthorized branch with safe pull guidance", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      fs.writeFileSync(path.join(r.cwd, "review.txt"), "review\n");
      assert.equal((await r.runSd(["submit", "-d", "review work"])).status, 0, "submit review work");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd([
        "sidequest",
        "start",
        "pr-review",
        "-e",
        "review",
        "-r",
        root,
        "-s",
        "off",
      ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      const beforeHead = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();

      const beforeStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(beforeStatus.status, 0, `status in sidequest failed: ${beforeStatus.stderr || beforeStatus.stdout}`);
      const beforeSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(beforeStatus.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;

      const pulled = await r.runSdIn(sqPath, ["pull", "topic"]);
      assert.notEqual(pulled.status, 0, "sd pull topic should be rejected");
      const refusal = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(pulled.stdout) as { error?: string; hint?: string };
      assert.ok(
        /topic/i.test(refusal.error ?? "") &&
          /\bsd pull\b(?!\s+(?:review|main)\b)/i.test(refusal.hint ?? "") &&
          /\bsd pull main\b/i.test(refusal.hint ?? ""),
        "error names topic and hint names argumentless pull and main as allowed choices",
      );

      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), beforeHead, "rejected pull leaves HEAD unchanged");
      const afterStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(afterStatus.status, 0, `status after rejected pull failed: ${afterStatus.stderr || afterStatus.stdout}`);
      const afterSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(afterStatus.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      assert.equal(afterSummary.remoteBranch, beforeSummary.remoteBranch, "rejected pull leaves the remote branch binding unchanged");
      assert.equal(afterSummary.pr?.sourceRef, beforeSummary.pr?.sourceRef, "rejected pull leaves the PR source ref unchanged");
      assert.equal(afterSummary.pr?.targetRef, beforeSummary.pr?.targetRef, "rejected pull leaves the PR target ref unchanged");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("PR-backed sidequest rejects its target from a different remote", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "review"])).status, 0, "create review stream");
      fs.writeFileSync(path.join(r.cwd, "review.txt"), "review\n");
      assert.equal((await r.runSd(["submit", "-d", "review work"])).status, 0, "submit review work");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      assert.equal(r.runGit(["remote", "add", "upstream", remote]).status, 0, "upstream remote add failed");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd([
        "sidequest",
        "start",
        "pr-review",
        "-e",
        "review",
        "-r",
        root,
        "-s",
        "off",
      ]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      const beforeHead = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();

      const beforeStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(beforeStatus.status, 0, `status in sidequest failed: ${beforeStatus.stderr || beforeStatus.stdout}`);
      const beforeSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(beforeStatus.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      assert.equal(beforeSummary.remoteBranch, "review", "status binds the sidequest to review");
      assert.equal(beforeSummary.pr?.sourceRef, "refs/heads/review", "status records the review source ref");
      assert.equal(beforeSummary.pr?.targetRef, "refs/heads/main", "status records the main target ref");

      const pulled = await r.runSdIn(sqPath, ["pull", "main", "-r", "upstream"]);
      assert.notEqual(pulled.status, 0, "sd pull main -r upstream should be rejected");
      const refusal = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(pulled.stdout) as { error?: string; hint?: string };
      assert.match(refusal.error ?? "", /upstream/i, "error names the requested remote");
      assert.match(refusal.error ?? "", /origin/i, "error names the bound remote");
      assert.match(refusal.hint ?? "", /sd pull main\b.*(?:-r|--remote)\s+origin/i, "hint directs pull through origin");

      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), beforeHead, "rejected pull leaves HEAD unchanged");
      const afterStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(afterStatus.status, 0, `status after rejected pull failed: ${afterStatus.stderr || afterStatus.stdout}`);
      const afterSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } }; }. */ JSON.parse(afterStatus.stdout) as {
        data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string } } };
      }).data.summary;
      assert.equal(afterSummary.remoteBranch, beforeSummary.remoteBranch, "rejected pull leaves the remote branch binding unchanged");
      assert.equal(afterSummary.pr?.sourceRef, beforeSummary.pr?.sourceRef, "rejected pull leaves the PR source ref unchanged");
      assert.equal(afterSummary.pr?.targetRef, beforeSummary.pr?.targetRef, "rejected pull leaves the PR target ref unchanged");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sidequest fetch-only follows bound and recorded-target authorization without mutation", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "create", "topic"])).status, 0, "create topic stream");
      assert.equal((await r.runSdRaw(["push", "topic"])).status, 0, "publish topic target");
      assert.equal((await r.runSd(["stream", "switch", "default"])).status, 0, "return to default stream");

      const start = await r.runSd(["sidequest", "start", "fetch-only", "-r", root, "-s", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "sidequest review\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest review"])).status, 0, "submit in sidequest");
      const published = await r.runSdIn(sqPath, ["push", "review", "-t", "topic"]);
      assert.equal(published.status, 0, `publish review with topic target failed: ${published.stderr || published.stdout}`);

      const beforeHead = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const beforeContent = fs.readFileSync(path.join(sqPath, "app.txt"), "utf8");
      const beforeStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(beforeStatus.status, 0, `status before fetch-only failed: ${beforeStatus.stderr || beforeStatus.stdout}`);
      const beforeSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string; targetSource?: string; }; }; }; }. */ JSON.parse(beforeStatus.stdout) as {
        data: {
          summary: {
            remoteBranch?: string;
            pr?: {
              sourceRef?: string;
              targetRef?: string;
              targetSource?: string;
            };
          };
        };
      }).data.summary;
      assert.equal(beforeSummary.remoteBranch, "review", "status captures the bound review branch");
      assert.equal(beforeSummary.pr?.sourceRef, "refs/heads/review", "status captures the review source ref");
      assert.equal(beforeSummary.pr?.targetRef, "refs/heads/topic", "status captures the recorded target ref");
      assert.equal(beforeSummary.pr?.targetSource, "explicit", "status captures explicit target provenance");

      advanceRemoteBranch(remote, "review", "remote review advance\n");
      const reviewTip = remoteTip(r, "review");
      advanceRemoteBranch(remote, "topic", "remote topic advance\n");
      const topicTip = remoteTip(r, "topic");

      const boundFetch = await r.runSdIn(sqPath, ["pull", "-e"]);
      assert.equal(boundFetch.status, 0, `bound fetch-only failed: ${boundFetch.stderr || boundFetch.stdout}`);
      assert.equal(
        r.runGitIn(sqPath, ["rev-parse", "refs/remotes/origin/review"]).stdout.trim(),
        reviewTip,
        "bound fetch-only fetches review from origin",
      );
      assert.equal(remoteTip(r, "review"), reviewTip, "bound fetch-only leaves the remote review tip unchanged");
      assert.equal(remoteTip(r, "topic"), topicTip, "bound fetch-only leaves the remote topic tip unchanged");

      const targetFetch = await r.runSdIn(sqPath, ["pull", "topic", "-e"]);
      assert.equal(targetFetch.status, 0, `recorded-target fetch-only failed: ${targetFetch.stderr || targetFetch.stdout}`);
      assert.equal(
        r.runGitIn(sqPath, ["rev-parse", "refs/remotes/origin/topic"]).stdout.trim(),
        topicTip,
        "recorded-target fetch-only fetches topic from origin",
      );
      assert.equal(remoteTip(r, "review"), reviewTip, "recorded-target fetch-only leaves the remote review tip unchanged");
      assert.equal(remoteTip(r, "topic"), topicTip, "recorded-target fetch-only leaves the remote topic tip unchanged");

      const randomFetch = await r.runSdIn(sqPath, ["pull", "random", "-e"]);
      assert.notEqual(randomFetch.status, 0, "random fetch-only should be rejected");
      const refusal = /* SAFETY: asserted as { error?: string; hint?: string }. */ JSON.parse(randomFetch.stdout) as { error?: string; hint?: string };
      assert.match(refusal.error ?? "", /random|bound|authorized|allowed/i, "random rejection names the unsafe branch");
      assert.match(refusal.hint ?? "", /sd pull|review|topic/i, "random rejection provides safe pull guidance");
      assert.equal(remoteTip(r, "review"), reviewTip, "rejection leaves the remote review tip unchanged");
      assert.equal(remoteTip(r, "topic"), topicTip, "rejection leaves the remote topic tip unchanged");

      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), beforeHead, "fetch-only leaves HEAD unchanged");
      assert.equal(fs.readFileSync(path.join(sqPath, "app.txt"), "utf8"), beforeContent, "fetch-only leaves worktree content unchanged");

      const afterStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(afterStatus.status, 0, `status after fetch-only failed: ${afterStatus.stderr || afterStatus.stdout}`);
      const afterSummary = (/* SAFETY: asserted as { data: { summary: { remoteBranch?: string; pr?: { sourceRef?: string; targetRef?: string; targetSource?: string; }; }; }; }. */ JSON.parse(afterStatus.stdout) as {
        data: {
          summary: {
            remoteBranch?: string;
            pr?: {
              sourceRef?: string;
              targetRef?: string;
              targetSource?: string;
            };
          };
        };
      }).data.summary;
      assert.equal(afterSummary.remoteBranch, beforeSummary.remoteBranch, "fetch-only preserves the remote branch binding");
      assert.equal(afterSummary.pr?.sourceRef, beforeSummary.pr?.sourceRef, "fetch-only preserves the source ref");
      assert.equal(afterSummary.pr?.targetRef, beforeSummary.pr?.targetRef, "fetch-only preserves the target ref");
      assert.equal(afterSummary.pr?.targetSource, beforeSummary.pr?.targetSource, "fetch-only preserves target provenance");
    } finally {
      await r.runSd(["sidequest", "abandon", "fetch-only", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

});
