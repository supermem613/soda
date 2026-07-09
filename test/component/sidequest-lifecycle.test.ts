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
  const registry = JSON.parse(fs.readFileSync(p, "utf8")) as {
    sidequests: Record<string, { baseSha: string; stream: string; originRef: string; originStream: string; path: string; state: string }>;
  };
  return registry.sidequests[name];
}

function rewriteSidequestRegistryEntry(r: TestRepo, name: string, patch: Record<string, unknown>): void {
  const p = path.join(r.home, ".sd", "sidequests.json");
  const registry = JSON.parse(fs.readFileSync(p, "utf8")) as {
    sidequests: Record<string, Record<string, unknown>>;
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

function advanceRemoteBranch(remote: string, branch: string, content: string): string {
  const other = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
  try {
    assert.equal(other.runGit(["remote", "add", "origin", remote]).status, 0);
    assert.equal(other.runGit(["fetch", "-q", "origin", branch]).status, 0);
    assert.equal(other.runGit(["checkout", "-q", "FETCH_HEAD"]).status, 0);
    const tip = other.runGit(["rev-parse", "HEAD"]).stdout.trim();
    assert.equal(other.runGit(["update-ref", `refs/heads/${branch}`, tip]).status, 0);
    assert.equal(other.runGit(["checkout", "-q", branch]).status, 0);
    fs.writeFileSync(path.join(other.cwd, "app.txt"), content);
    assert.equal(other.runGit(["add", "app.txt"]).status, 0);
    assert.equal(other.runGit(["commit", "-q", "-m", "remote update"]).status, 0);
    assert.equal(other.runGit(["push", "-q", "origin", branch]).status, 0);
    return other.runGit(["rev-parse", "HEAD"]).stdout.trim();
  } finally {
    other.destroy();
  }
}

function setRemoteBranchTip(remote: string, branch: string, tip: string): void {
  const refPath = path.join(remote, "refs", "heads", branch);
  fs.mkdirSync(path.dirname(refPath), { recursive: true });
  fs.writeFileSync(refPath, `${tip}\n`, "utf8");
}

function deleteRemoteBranch(remote: string, branch: string): void {
  fs.rmSync(path.join(remote, "refs", "heads", branch), { force: true });
}

describe("sd sidequest — native worktree lifecycle", () => {
  it("uses configured sidequest.sparse when --sparse is omitted", async () => {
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

      const start = await r.runSd(["sidequest", "start", "configured", "--root", root, "--setup", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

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

      const start = await r.runSd(["sidequest", "start", "bad-sparse", "--root", root, "--setup", "off"]);
      assert.notEqual(start.status, 0, "configured sparse paths with an empty segment should fail");
      assert.match(JSON.parse(start.stdout).error, /sidequest\.sparse|empty|segment/i, "the failure explains the configured sparse path");

      const list = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string }> };
      assert.equal(list.data.filter((d) => d.name === "bad-sparse").length, 0, "bad configured sparse start is not registered");
    } finally {
      await r.runSd(["sidequest", "abandon", "bad-sparse", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("lets explicit --sparse override configured sidequest.sparse", async () => {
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

      const start = await r.runSd(["sidequest", "start", "cli-sparse", "--root", root, "--setup", "off", "--sparse", "docs"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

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

      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const repaired = JSON.parse(fs.readFileSync(p, "utf8")) as { current: Record<string, string> };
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

      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const started = JSON.parse(start.stdout) as {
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
      const list = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string }> };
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
      const start = await r.runSd(["sidequest", "start", "wip", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feat work"])).status, 0, "submit in sidequest");
      const featTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();
      const originBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const fin = JSON.parse(finish.stdout).data[0] as { status: string; commit: string; parents: string[] };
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
      const start1 = await r.runSd(["sidequest", "start", "feat1", "--owner", "alice", "--root", root]);
      assert.equal(start1.status, 0, `start feat1 failed: ${start1.stderr || start1.stdout}`);
      const sq1 = (JSON.parse(start1.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat1")!.path!;
      const start2 = await r.runSd(["sidequest", "start", "feat2", "--owner", "alice", "--root", root]);
      assert.equal(start2.status, 0, `start feat2 failed: ${start2.stderr || start2.stdout}`);
      const sq2 = (JSON.parse(start2.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat2")!.path!;

      // Distinct files so the two co-based sidequests fold without conflict. Both
      // fork from the same origin tip, so finishing the first advances origin and
      // makes the second stale: the batch must refresh the second before folding.
      fs.writeFileSync(path.join(sq1, "f1.txt"), "one\n");
      assert.equal((await r.runSdIn(sq1, ["submit", "-d", "feat1 work"])).status, 0, "submit feat1");
      fs.writeFileSync(path.join(sq2, "f2.txt"), "two\n");
      assert.equal((await r.runSdIn(sq2, ["submit", "-d", "feat2 work"])).status, 0, "submit feat2");

      const finish = await r.runSd(["sidequest", "finish", "--owner", "alice"]);
      assert.equal(finish.status, 0, `batch finish failed: ${finish.stderr || finish.stdout}`);
      const receipts = (JSON.parse(finish.stdout) as {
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
          rc!.receipt && typeof rc!.receipt.mergeCommit === "string" && rc!.receipt.mergeCommit.length > 0,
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
      const start1 = await r.runSd(["sidequest", "start", "feat1", "--owner", "bob", "--root", root]);
      assert.equal(start1.status, 0, `start feat1 failed: ${start1.stderr || start1.stdout}`);
      const sq1 = (JSON.parse(start1.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat1")!.path!;
      const start2 = await r.runSd(["sidequest", "start", "feat2", "--owner", "bob", "--root", root]);
      assert.equal(start2.status, 0, `start feat2 failed: ${start2.stderr || start2.stdout}`);
      const sq2 = (JSON.parse(start2.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat2")!.path!;

      // Both edit the SAME file: finishing feat1 advances origin, and refreshing
      // feat2 onto that advanced origin conflicts.
      fs.writeFileSync(path.join(sq1, "app.txt"), "from-feat1\n");
      assert.equal((await r.runSdIn(sq1, ["submit", "-d", "feat1 work"])).status, 0, "submit feat1");
      fs.writeFileSync(path.join(sq2, "app.txt"), "from-feat2\n");
      assert.equal((await r.runSdIn(sq2, ["submit", "-d", "feat2 work"])).status, 0, "submit feat2");

      const finish = await r.runSd(["sidequest", "finish", "--owner", "bob"]);
      assert.equal(finish.status, 0, `batch finish failed: ${finish.stderr || finish.stdout}`);
      const receipts = (JSON.parse(finish.stdout) as {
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      assert.ok(sqPath && fs.existsSync(sqPath), "sidequest worktree dir exists on disk");

      const list = await r.runSdIn(sqPath, ["stream"]);
      assert.equal(list.status, 0, `bare stream listing from inside the sidequest failed: ${list.stderr || list.stdout}`);

      const rebind = await r.runSdIn(sqPath, ["stream", "feat"]);
      assert.equal(rebind.status, 0, `re-running the bound stream failed: ${rebind.stderr || rebind.stdout}`);

      const switched = await r.runSdIn(sqPath, ["stream", "other"]);
      assert.notEqual(switched.status, 0, "switching away from the bound stream inside the sidequest is refused");
      const err = JSON.parse(switched.stdout).error as string;
      assert.match(err, /sidequest\s+feat/i, "the refusal names the sidequest");
      assert.match(err, /bound stream|switch(?:ing)? away/i, "the refusal mentions the bound stream or switching away");

      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/other"]).status,
        0,
        "the attempted switch does not create a new stream ref",
      );

      const after = await r.runSdIn(sqPath, ["stream"]);
      assert.equal(after.status, 0, `stream listing after refusal failed: ${after.stderr || after.stdout}`);
      const current = (JSON.parse(after.stdout) as { data: Array<{ name?: string; current?: boolean }> }).data.find(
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

      await r.runSd(["stream", "review"]);
      await r.open("edit", ["app.txt"], { content: "review work\n" });
      await r.runSd(["submit", "-d", "review step"]);
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      const reviewTip = r.runGit(["rev-parse", "refs/sd/streams/review"]).stdout.trim();
      await r.runSd(["stream", "default"]);

      const start = await r.runSd(["sidequest", "start", "pr-review", "--from-stream", "review", "--root", root, "--setup", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const entry = readSidequestRegistryEntry(r, "pr-review");
      assert.equal(entry.stream, "review", "the sidequest reuses the bound review stream");
      assert.equal(entry.state, "published", "the sidequest enters published state");
      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/pr-review"]).status,
        0,
        "start --from-stream does not mint an unbound child stream",
      );

      const sqStatus = await r.runSdIn(sqPath, ["status"]);
      assert.equal(sqStatus.status, 0, `status inside published sidequest failed: ${sqStatus.stderr || sqStatus.stdout}`);
      const summary = (JSON.parse(sqStatus.stdout) as { data: { summary: { stream?: string; remoteBranch?: string; pr?: { sourceRef?: string } } } }).data.summary;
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


  it("sidequest sync adopts remote PR changes before lease pushing local fixes", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      await r.runSd(["stream", "review"]);
      await r.open("edit", ["app.txt"], { content: "review base\n" });
      await r.runSd(["submit", "-d", "review base"]);
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      await r.runSd(["stream", "default"]);
      const start = await r.runSd(["sidequest", "start", "pr-review", "--from-stream", "review", "--root", root, "--setup", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const adoptedTip = advanceRemoteBranch(remote, "review", "REMOTE 1\n");
      const adopt = await r.runSd(["sidequest", "sync", "pr-review"]);
      assert.equal(adopt.status, 0, `sidequest sync failed: ${adopt.stderr || adopt.stdout}`);
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), adoptedTip, "sync adopts the advanced remote tip first");

      fs.writeFileSync(path.join(sqPath, "app.txt"), "LOCAL 2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local fix"])).status, 0, "submit local fix in sidequest");
      const localTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const pushed = await r.runSd(["sidequest", "sync", "pr-review"]);
      assert.equal(pushed.status, 0, `pushing sidequest sync failed: ${pushed.stderr || pushed.stdout}`);
      assert.equal(remoteTip(r, "review"), localTip, "sync pushes the local fix after adoption");
      const streams = JSON.parse(fs.readFileSync(path.join(r.cwd, ".sd", "streams.json"), "utf8")) as {
        streams: Record<string, { lastPushedTip?: string; pr?: { lastSeenRemoteTip?: string } }>;
      };
      assert.equal(streams.streams.review?.lastPushedTip, localTip, "sync advances lastPushedTip after push");
      assert.equal(streams.streams.review?.pr?.lastSeenRemoteTip, localTip, "sync advances lastSeenRemoteTip after push");

      const adoptedAgain = advanceRemoteBranch(remote, "review", "REMOTE 3\n");
      const adoptAgain = await r.runSd(["sidequest", "sync", "pr-review"]);
      assert.equal(adoptAgain.status, 0, `follow-up adopt sync failed: ${adoptAgain.stderr || adoptAgain.stdout}`);
      assert.equal(r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim(), adoptedAgain, "sync re-adopts remote movement before the next local fix");

      fs.writeFileSync(path.join(sqPath, "app.txt"), "LOCAL 4\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local fix 2"])).status, 0, "submit second local fix in sidequest");
      const blockedPush = await r.runSdIn(sqPath, ["push"]);
      assert.notEqual(blockedPush.status, 0, "raw push stays blocked in a published sidequest");
      assert.match(JSON.parse(blockedPush.stdout).error, /sidequest/i, "the raw push refusal still points at the sidequest guard");

      const syncAgain = await r.runSd(["sidequest", "sync", "pr-review"]);
      assert.equal(syncAgain.status, 0, `follow-up sidequest sync failed: ${syncAgain.stderr || syncAgain.stdout}`);
      const afterFollowUp = JSON.parse(fs.readFileSync(path.join(r.cwd, ".sd", "streams.json"), "utf8")) as {
        streams: Record<string, { lastPushedTip?: string; pr?: { lastSeenRemoteTip?: string } }>;
      };
      const finalTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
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

  it("sidequest sync records inbound conflicts and does not push", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    const remote = withOrigin(r);
    try {
      await r.runSd(["stream", "review"]);
      await r.open("edit", ["app.txt"], { content: "review base\n" });
      await r.runSd(["submit", "-d", "review base"]);
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      await r.runSd(["stream", "default"]);
      const start = await r.runSd(["sidequest", "start", "pr-review", "--from-stream", "review", "--root", root, "--setup", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const remoteAdvanced = advanceRemoteBranch(remote, "review", "REMOTE CONFLICT\n");
      fs.writeFileSync(path.join(sqPath, "app.txt"), "LOCAL CONFLICT\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "local conflict"])).status, 0, "submit local conflict in sidequest");

      const sync = await r.runSd(["sidequest", "sync", "pr-review"]);
      assert.equal(sync.status, 0, `conflicted sidequest sync should record, not hard-fail: ${sync.stderr || sync.stdout}`);
      const syncData = JSON.parse(sync.stdout) as { data: Array<{ status?: string; conflicts?: Array<{ path?: string }> }> };
      assert.equal(syncData.data[0]?.status, "conflicted", "sync reports conflicted when inbound review changes collide");
      assert.equal(syncData.data[0]?.conflicts?.[0]?.path, "app.txt", "sync names the conflicted path");
      assert.equal(remoteTip(r, "review"), remoteAdvanced, "no push occurs while inbound conflicts are unresolved");
      const conflicts = JSON.parse((await r.runSdIn(sqPath, ["conflicts"])).stdout) as { data: Array<{ path?: string }> };
      assert.equal(conflicts.data[0]?.path, "app.txt", "the sidequest carries the inbound conflict state");

      assert.equal((await r.runSdIn(sqPath, ["resolve", "app.txt", "--accept", "review"])).status, 0, "resolve keeps the local side");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "merge review"])).status, 0, "submit finalizes the conflict merge");
      const mergedTip = r.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      const resumed = await r.runSd(["sidequest", "sync", "pr-review"]);
      assert.equal(resumed.status, 0, `resumed sidequest sync failed: ${resumed.stderr || resumed.stdout}`);
      assert.equal(remoteTip(r, "review"), mergedTip, "re-running sync after resolution completes the push half");
    } finally {
      await r.runSd(["sidequest", "abandon", "pr-review", "-f"]).catch(() => undefined);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sidequest close records landed receipt and refuses unverifiable close", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "review"])).status, 0, "create review stream");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "review change\n");
      assert.equal((await r.runSd(["submit", "-d", "review work"])).status, 0, "submit review work");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");

      const sourceTip = remoteTip(r, "review");
      const mainTip = remoteTip(r, "main");
      const start = await r.runSd(["sidequest", "start", "pr-review", "--from-stream", "review"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      const sidequestStatus = await r.runSd(["sidequest", "status", "pr-review"]);
      assert.equal(sidequestStatus.status, 0, `sidequest status failed: ${sidequestStatus.stderr || sidequestStatus.stdout}`);
      const statusRecord = JSON.parse(sidequestStatus.stdout).data[0] as {
        state?: string;
        prBacked?: boolean;
        localTip?: string;
        remoteTip?: string;
        targetTip?: string;
        drift?: string;
        pr?: { sourceRef?: string; targetRef?: string };
      };
      assert.equal(statusRecord.state, "published", "status reports the published lifecycle state");
      assert.equal(statusRecord.prBacked, true, "status reports that the sidequest is PR-backed");
      assert.equal(statusRecord.localTip, sourceTip, "status reports the local stream tip");
      assert.equal(statusRecord.remoteTip, sourceTip, "status reports the remote review tip");
      assert.equal(statusRecord.targetTip, mainTip, "status reports the remote target tip");
      assert.equal(statusRecord.drift, "up-to-date", "status reports no local/remote drift before close");
      assert.equal(statusRecord.pr?.sourceRef, "refs/heads/review", "status surfaces the bound review ref");
      assert.equal(statusRecord.pr?.targetRef, "refs/heads/main", "status surfaces the bound target ref");

      const refused = await r.runSd(["sidequest", "close", "pr-review"]);
      assert.notEqual(refused.status, 0, "close refuses while the review is still open and unverifiable");
      assert.match(JSON.parse(refused.stdout).error, /verify|landed|target/i, "the refusal explains that close could not verify a landed review");
      assert.equal(readSidequestRegistryEntry(r, "pr-review").state, "published", "refused close leaves the sidequest published");

      setRemoteBranchTip(remote, "main", sourceTip);
      const closed = await r.runSd(["sidequest", "close", "pr-review"]);
      assert.equal(closed.status, 0, `close failed: ${closed.stderr || closed.stdout}`);
      const closeRecord = JSON.parse(closed.stdout).data[0] as {
        status?: string;
        outcome?: string;
        cleanup?: string;
        receipt?: {
          outcome?: string;
          verifiedBy?: string;
          sourceTip?: string;
          targetTip?: string;
          targetRef?: string;
        };
      };
      assert.equal(closeRecord.status, "closed", "close reports a closed receipt");
      assert.equal(closeRecord.outcome, "landed", "close records a landed outcome once the target contains the review tip");
      assert.ok(closeRecord.cleanup === "pruned" || closeRecord.cleanup === "orphaned", "close reports how the sidequest cleanup completed");
      assert.equal(closeRecord.receipt?.outcome, "landed", "the close receipt records a landed review");
      assert.equal(closeRecord.receipt?.verifiedBy, "ancestor", "close records that plain ancestry proved the review landed");
      assert.equal(closeRecord.receipt?.sourceTip, sourceTip, "receipt carries the landed review tip");
      assert.equal(closeRecord.receipt?.targetTip, sourceTip, "receipt carries the target tip that proved the landing");
      assert.equal(closeRecord.receipt?.targetRef, "refs/heads/main", "receipt records the landed target ref");
      assert.equal(r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/review"]).status, 1, "close prunes the published review stream ref");
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("sidequest close --abandoned records an abandoned receipt once the review branch disappears", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const remote = withOrigin(r);
    try {
      assert.equal((await r.runSd(["stream", "review"])).status, 0, "create review stream");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "review change\n");
      assert.equal((await r.runSd(["submit", "-d", "review work"])).status, 0, "submit review work");
      assert.equal((await r.runSdRaw(["push", "review"])).status, 0, "publish review stream");
      const sourceTip = remoteTip(r, "review");
      const start = await r.runSd(["sidequest", "start", "pr-review", "--from-stream", "review"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      deleteRemoteBranch(remote, "review");
      const closed = await r.runSd(["sidequest", "close", "pr-review", "--abandoned"]);
      assert.equal(closed.status, 0, `abandoned close failed: ${closed.stderr || closed.stdout}`);
      const closeRecord = JSON.parse(closed.stdout).data[0] as {
        outcome?: string;
        receipt?: { outcome?: string; verifiedBy?: string; sourceTip?: string };
      };
      assert.equal(closeRecord.outcome, "abandoned", "close records an abandoned outcome when the review branch disappears");
      assert.equal(closeRecord.receipt?.outcome, "abandoned", "the close receipt records the abandoned review");
      assert.equal(closeRecord.receipt?.verifiedBy, "source-branch-missing", "close records how it verified the abandoned review");
      assert.equal(closeRecord.receipt?.sourceTip, sourceTip, "receipt preserves the last published review tip");
    } finally {
      r.destroy();
      fs.rmSync(path.dirname(remote), { recursive: true, force: true });
    }
  });

  it("refuses local-only publish and reconcile commands from inside an active sidequest", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      assert.ok(sqPath && fs.existsSync(sqPath), "sidequest worktree dir exists on disk");

      const streamBefore = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();

      for (const args of [
        ["push"],
        ["push", "-n"],
        ["push", "remote-branch"],
      ] as Array<string[]>) {
        const result = await r.runSdIn(sqPath, args);
        assert.notEqual(result.status, 0, `sd ${args.join(" ")} should be refused from inside the sidequest`);
        const error = JSON.parse(result.stdout).error as string;
        assert.match(error, /sidequests are local-only/i, "the refusal says sidequests are local-only");
        assert.match(error, /sd push/i, "the refusal mentions sd push");
        assert.equal(
          r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim(),
          streamBefore,
          `sd ${args.join(" ")} leaves the sidequest stream intact`,
        );
      }

      const sync = await r.runSdIn(sqPath, ["sync"]);
      assert.notEqual(sync.status, 0, "sd sync should be refused from inside the sidequest");
      const syncError = JSON.parse(sync.stdout).error as string;
      assert.match(syncError, /sidequests are local-only/i, "sync refusal says sidequests are local-only");
      assert.match(syncError, /sd sync/i, "sync refusal mentions sd sync");

      const pull = await r.runSdIn(sqPath, ["pull"]);
      assert.notEqual(pull.status, 0, "sd pull should be refused from inside the sidequest");
      const pullError = JSON.parse(pull.stdout).error as string;
      assert.match(pullError, /sidequests are local-only/i, "pull refusal says sidequests are local-only");
      assert.match(pullError, /sd pull/i, "pull refusal mentions sd pull");

      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim(),
        streamBefore,
        "the sidequest stream ref is unchanged after push/sync/pull guards",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses to finish a sidequest with raw uncommitted edits not yet discovered by sd", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const got = await r.runSd(["sidequest", "path", "feat"]);
      assert.equal(got.status, 0, `path failed: ${got.stderr || got.stdout}`);
      const rec = (JSON.parse(got.stdout) as { data: Array<{ name?: string; path?: string }> }).data[0];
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root, "--setup", "off"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status in sidequest failed: ${status.stderr || status.stdout}`);
      const summary = (JSON.parse(status.stdout) as {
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
      assert.equal((await r.runSd(["sidequest", "start", "feat", "--root", root])).status, 0, "start");

      // Before the origin moves, the sidequest is level with its fork point.
      const list0 = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string; originAhead?: number }> };
      const before = list0.data.find((d) => d.name === "feat")!;
      assert.equal(before.originAhead, 0, "originAhead is 0 before the origin advances");

      // Advance the origin (main) by two commits via plain git.
      r.externalCommit("other.txt", "x\n", "origin c2");
      r.externalCommit("other.txt", "y\n", "origin c3");

      const list1 = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string; originAhead?: number }> };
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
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
      const start = await r.runSd(["sidequest", "start", "solo", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feat work"])).status, 0, "submit in sidequest");
      const featTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();

      // The origin worktree (where feat was started, on the default stream) is
      // switched to a different stream. feat must fold into its ORIGIN line, not
      // wherever the worktree wandered to.
      assert.equal((await r.runSd(["stream", "other"])).status, 0, "origin switches to another stream");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish refuses once the origin moved off the start line");
      assert.match(JSON.parse(finish.stdout).error, /moved off|default|line|stream/i, "the refusal explains the moved origin");

      // feat is untouched: not folded into 'other', not pruned.
      assert.equal(r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim(), featTip, "the sidequest stream is intact");
      const list = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string }> };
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      // The sidequest and the origin change the SAME line, so refresh conflicts.
      fs.writeFileSync(path.join(sqPath, "app.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest edit"])).status, 0, "submit in sidequest");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "origin\n");
      assert.equal((await r.runSd(["submit", "-d", "origin edit"])).status, 0, "origin advances on the same line");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish refuses before touching origin when refresh is required");

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, "a conflicted refresh records conflicts, it does not hard-fail");
      const d = JSON.parse(refresh.stdout).data[0] as { status: string; conflicts?: Array<{ path?: string }> };
      assert.equal(d.status, "conflicted", "status is conflicted");
      // OUTPUT.md s6: nest the conflict list, do not emit a kind-discriminated flat stream.
      assert.ok(Array.isArray(d.conflicts), "conflicts is a nested array");
      assert.ok(d.conflicts!.some((c) => c.path === "app.txt"), "the conflicted path is listed in the array");

      // The sidequest survives as active; resolve inside the sidequest, then continue.
      const listed = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as { data: Array<{ name?: string; state?: string }> };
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "side.txt"), "side\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "submit in sidequest");
      const beforeTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();

      r.externalCommit("origin.txt", "origin\n", "origin advance");
      const originTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
      const refreshed = JSON.parse(refresh.stdout).data[0] as { status?: string; name?: string; stream?: string };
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest edit"])).status, 0, "submit in sidequest");
      fs.writeFileSync(path.join(r.cwd, "app.txt"), "origin\n");
      assert.equal((await r.runSd(["submit", "-d", "origin edit"])).status, 0, "origin advances on the same line");

      const beforeTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();
      const beforeBase = readSidequestRegistryEntry(r, "feat").baseSha;

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
      const conflicted = JSON.parse(refresh.stdout).data[0] as { status?: string; conflicts?: Array<{ path?: string }> };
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
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      r.externalCommit("origin.txt", "origin\n", "origin advance");
      const refresh = await r.runSdIn(sqPath, ["sidequest", "refresh"]);
      assert.equal(refresh.status, 0, `refresh from inside the sidequest failed: ${refresh.stderr || refresh.stdout}`);
      const refreshed = JSON.parse(refresh.stdout).data[0] as { status?: string; name?: string };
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
      const aliceStart = await r.runSd(["sidequest", "start", "feat", "--owner", "alice", "--root", root]);
      assert.equal(aliceStart.status, 0, `start with owner failed: ${aliceStart.stderr || aliceStart.stdout}`);
      const aliceStarted = JSON.parse(aliceStart.stdout) as { data: Array<{ name?: string; owner?: string }> };
      const aliceEntry = aliceStarted.data.find((d) => d.name === "feat");
      assert.ok(aliceEntry, "start reports the started sidequest");
      assert.equal(aliceEntry!.owner, "alice", "start records the sidequest owner");

      const bobStart = await r.runSd(["sidequest", "start", "other", "--owner", "bob", "--root", root]);
      assert.equal(bobStart.status, 0, `start for the second owner failed: ${bobStart.stderr || bobStart.stdout}`);

      const list = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as {
        data: Array<{ name?: string; owner?: string; lastActivity?: unknown }>;
      };
      const listedFeat = list.data.find((d) => d.name === "feat");
      assert.ok(listedFeat, "list includes the alice-owned sidequest");
      assert.equal(listedFeat!.owner, "alice", "list reports the owner for the sidequest");
      assert.ok("lastActivity" in listedFeat!, "list reports a derived lastActivity");
      assert.ok(listedFeat!.lastActivity !== undefined, "lastActivity is populated");

      const scoped = JSON.parse((await r.runSd(["sidequest", "list", "--owner", "alice"])).stdout) as {
        data: Array<{ name?: string; owner?: string }>;
      };
      assert.ok(scoped.data.some((d) => d.name === "feat"), "owner-scoped list includes alice's sidequest");
      assert.ok(!scoped.data.some((d) => d.name === "other"), "owner-scoped list excludes bob's sidequest");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

});
