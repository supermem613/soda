import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawnSync } from "node:child_process";
import { runCli } from "../../src/cli/runCli.js";
import { ExitSignal, type PlatformHost } from "../../src/platform/host.js";
import { TestRepo, distAvailable, type RunResult } from "../e2e/harness.js";

const skipAll = !distAvailable();

// Interop coverage for the divergence reconciler driven through `sd sync`
// (the pull + publish super-set). `sd pull` shares the same engine without the
// publish half.
//
// Each clone runs sd in-process against a shared bare remote with its OWN
// isolated HOME so ~/.sd workspace state and the per-repo lock do not coordinate
// across clones. The only cross-clone coordinator is the remote ref
// fast-forward compare-and-swap, which is exactly the mechanism under test.
// These tests prove:
//   1. Two divergent append-only edits union with zero loss.
//   2. A true same-path conflict aborts and changes nothing.
//   3. N concurrent appenders all land under real contention (the friction
//      removal that motivates the command).
//   4. The raw git mechanism rejects a divergent append, the red baseline.

// soda is JSON-only: every sd command emits a JSON envelope on stdout, and
// SodaError failures are JSON on stdout too (not human text on stderr). These
// tests parse that JSON.
interface RunResultEnvelope {
  status: number;
  stdout: string;
  stderr: string;
}

function cloneEnv(home: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    HOME: home,
    USERPROFILE: home,
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    GIT_CONFIG_GLOBAL: path.join(home, ".gitconfig-empty"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

function git(args: string[], cwd: string, home?: string): RunResultEnvelope {
  const r = spawnSync("git", args, {
    cwd,
    env: home ? cloneEnv(home) : process.env,
    encoding: "utf8",
  });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

function makeHost(home: string): { host: PlatformHost; stdout: () => string; stderr: () => string } {
  let stdout = "";
  let stderr = "";
  let exitCode = 0;

  return {
    host: {
      out: (s) => {
        stdout += s;
      },
      err: (s) => {
        stderr += s;
      },
      setExitCode: (code) => {
        exitCode = code;
      },
      exit: (code) => {
        throw new ExitSignal(code);
      },
      homeDir: () => home,
      exitCode: () => exitCode,
    },
    stdout: () => stdout,
    stderr: () => stderr,
  };
}

async function sd(args: string[], cwd: string, home: string): Promise<RunResultEnvelope> {
  const capture = makeHost(home);
  let status = 0;
  try {
    status = await runCli(args, capture.host, { workingDir: cwd });
  } catch (err) {
    if (err instanceof ExitSignal) {
      status = err.code;
    } else {
      throw err;
    }
  }
  return { status, stdout: capture.stdout(), stderr: capture.stderr() };
}

async function sdAsync(args: string[], cwd: string, home: string): Promise<RunResultEnvelope> {
  return sd(args, cwd, home);
}

interface World {
  root: string;
  remote: string;
}

/** Build a bare remote seeded with `baseContent` at `log.jsonl` on main. */
function newWorld(baseContent: string): World {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-")));
  const remote = path.join(root, "remote.git");
  git(["init", "--bare", "-b", "main", remote], root);

  const seed = makeClone(root, remote, "seed");
  fs.writeFileSync(path.join(seed.dir, "log.jsonl"), baseContent);
  git(["add", "log.jsonl"], seed.dir, seed.home);
  git(["commit", "-qm", "base"], seed.dir, seed.home);
  const push = git(["push", "-q", "origin", "main"], seed.dir, seed.home);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);
  return { root, remote };
}

interface Clone {
  dir: string;
  home: string;
}

function makeClone(root: string, remote: string, name: string): Clone {
  const home = fs.mkdtempSync(path.join(root, `home-${name}-`));
  const dir = path.join(root, `clone-${name}`);
  const c = git(["clone", "-q", remote, dir], root, home);
  assert.equal(c.status, 0, `clone failed: ${c.stderr}`);
  git(["config", "user.email", `${name}@t`], dir, home);
  git(["config", "user.name", name], dir, home);
  return { dir, home };
}

/**
 * A fresh repo on an unborn `main` (no commits yet) whose origin points at the
 * shared remote. Used to prove preview mirrors the real "no commits" failure
 * rather than inventing a publish.
 */
function freshRepo(root: string, remote: string, name: string): Clone {
  const home = fs.mkdtempSync(path.join(root, `home-${name}-`));
  const dir = path.join(root, `fresh-${name}`);
  fs.mkdirSync(dir, { recursive: true });
  assert.equal(git(["init", "-q", "-b", "main", dir], root, home).status, 0);
  git(["remote", "add", "origin", remote], dir, home);
  git(["config", "user.email", `${name}@t`], dir, home);
  git(["config", "user.name", name], dir, home);
  return { dir, home };
}

/** Append a line to log.jsonl and commit it locally (no push). */
function appendCommit(c: Clone, line: string): void {
  fs.appendFileSync(path.join(c.dir, "log.jsonl"), line);
  git(["add", "log.jsonl"], c.dir, c.home);
  const r = git(["commit", "-qm", `append ${line.trim()}`], c.dir, c.home);
  assert.equal(r.status, 0, `commit failed: ${r.stderr}`);
}

/** Read log.jsonl directly from the bare remote's main tip. */
function remoteLog(remote: string): string {
  return git(["--git-dir", remote, "show", "main:log.jsonl"], remote).stdout;
}

function remoteTip(remote: string): string {
  return git(["--git-dir", remote, "rev-parse", "main"], remote).stdout.trim();
}

function cleanup(w: World): void {
  fs.rmSync(w.root, { recursive: true, force: true });
}

/**
 * Install a pre-receive hook on the bare remote that rejects every push with a
 * fixed message. This stands in for a protected branch, a policy gate, or any
 * server-side hook that declines a push permanently rather than under
 * contention.
 */
function installRejectHook(remote: string, message: string): void {
  const hookDir = path.join(remote, "hooks");
  fs.mkdirSync(hookDir, { recursive: true });
  const hook = path.join(hookDir, "pre-receive");
  fs.writeFileSync(hook, `#!/bin/sh\necho "${message}" 1>&2\nexit 1\n`);
  fs.chmodSync(hook, 0o755);
}

describe("interop sd sync reconcile", () => {
  it("unions two divergent append-only edits with zero loss", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const b = makeClone(w.root, w.remote, "b");

      appendCommit(a, "lA\n");
      const ra = await sd(["sync"], a.dir, a.home);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);

      appendCommit(b, "lB\n");
      const rb = await sd(["sync"], b.dir, b.home);
      assert.equal(rb.status, 0, `B sync failed: ${rb.stderr}`);
      const rbRec = JSON.parse(rb.stdout).data[0];
      assert.equal(rbRec.status, "reconciled");
      assert.equal(rbRec.branch, "main");
      assert.equal(rbRec.upstream, "origin/main");

      assert.equal(remoteLog(w.remote), "l0\nlA\nlB\n");
    } finally {
      cleanup(w);
    }
  });

  it("aborts on a true same-path conflict and changes nothing", async () => {
    const w = newWorld("shared\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const b = makeClone(w.root, w.remote, "b");

      fs.writeFileSync(path.join(a.dir, "log.jsonl"), "A-edit\n");
      git(["commit", "-qam", "a edit"], a.dir, a.home);
      const ra = await sd(["sync"], a.dir, a.home);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);
      const remoteAfterA = remoteTip(w.remote);

      fs.writeFileSync(path.join(b.dir, "log.jsonl"), "B-edit\n");
      git(["commit", "-qam", "b edit"], b.dir, b.home);
      const bTipBefore = git(["rev-parse", "main"], b.dir, b.home).stdout.trim();

      const rb = await sd(["sync"], b.dir, b.home);
      assert.notEqual(rb.status, 0, "B sync must abort on conflict");
      const rbErr = JSON.parse(rb.stdout).error;
      assert.match(rbErr, /conflict/i);
      assert.match(rbErr, /log\.jsonl/);

      assert.equal(remoteTip(w.remote), remoteAfterA, "remote moved on abort");
      assert.equal(
        git(["rev-parse", "main"], b.dir, b.home).stdout.trim(),
        bTipBefore,
        "B local ref moved on abort",
      );
    } finally {
      cleanup(w);
    }
  });

  it("lands all appends under concurrent cross-clone contention", async () => {
    const N = 6;
    const w = newWorld("l0\n");
    try {
      const clones: Clone[] = [];
      for (let i = 0; i < N; i += 1) {
        const c = makeClone(w.root, w.remote, `c${i}`);
        appendCommit(c, `line-${i}\n`);
        clones.push(c);
      }

      const results = await Promise.all(clones.map((c) => sdAsync(["sync"], c.dir, c.home)));
      results.forEach((r, i) => {
        assert.equal(r.status, 0, `clone ${i} sync failed: ${r.stderr}`);
      });

      const finalLog = remoteLog(w.remote);
      const lines = finalLog.split("\n").filter((l) => l.length > 0);
      assert.equal(lines.length, N + 1, `expected ${N + 1} lines, got:\n${finalLog}`);
      assert.equal(lines[0], "l0");
      for (let i = 0; i < N; i += 1) {
        const needle = `line-${i}`;
        assert.equal(
          lines.filter((l) => l === needle).length,
          1,
          `${needle} not present exactly once in:\n${finalLog}`,
        );
      }
    } finally {
      cleanup(w);
    }
  });

  it("surfaces a permanent push reject loudly instead of exhausting retries", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      appendCommit(a, "lA\n");
      installRejectHook(w.remote, "pre-receive hook declined: protected branch");

      const ra = await sd(["sync"], a.dir, a.home);

      assert.notEqual(ra.status, 0, "sync must fail on a permanent push reject");
      const raErr = JSON.parse(ra.stdout).error;
      assert.match(raErr, /pre-receive hook declined|protected branch/i);
      assert.match(raErr, /rejected/i);
      assert.doesNotMatch(
        raErr,
        /could not converge|exhausted/i,
        "a permanent reject must not be reported as retry exhaustion",
      );

      assert.equal(remoteLog(w.remote), "l0\n");
    } finally {
      cleanup(w);
    }
  });

  it("sd pull on an ahead branch does not block on opened files", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      appendCommit(a, "lA\n");
      fs.appendFileSync(path.join(a.dir, "log.jsonl"), "uncommitted\n");
      const open = await sd(["opened"], a.dir, a.home);
      assert.equal(open.status, 0, `opened failed: ${open.stderr}`);
      const openFiles = (JSON.parse(open.stdout).data.changelists ?? []).flatMap(
        (c: { files?: Array<{ path?: string }> }) => c.files ?? [],
      );
      assert.ok(
        openFiles.some((f: { path?: string }) => /log\.jsonl/.test(f.path ?? "")),
        `log.jsonl should be opened: ${open.stdout}`,
      );

      const pull = await sd(["pull"], a.dir, a.home);
      assert.equal(pull.status, 0, `pull must not block on opened files when ahead: ${pull.stderr}`);
      assert.match(JSON.parse(pull.stdout).data[0].status, /ahead/i);
      assert.equal(remoteLog(w.remote), "l0\n");
    } finally {
      cleanup(w);
    }
  });

  it("sd pull -n against an invalid remote surfaces the fetch error", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const out = await sd(["pull", "-n", "-r", "definitelymissing"], a.dir, a.home);
      assert.notEqual(out.status, 0, "invalid-remote preview must error, not report up-to-date");
      assert.match(out.stderr + out.stdout, /fetch|remote|definitelymissing/i);
      assert.doesNotMatch(out.stdout, /up.to.date/i, "a failed fetch must not masquerade as up-to-date");
    } finally {
      cleanup(w);
    }
  });

  it("sd push -n against an invalid remote surfaces the fetch error", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const out = await sd(["push", "-n", "-r", "definitelymissing"], a.dir, a.home);
      assert.notEqual(out.status, 0, "invalid-remote preview must error, not report would-publish");
      assert.match(out.stderr + out.stdout, /fetch|remote|definitelymissing/i);
      assert.doesNotMatch(out.stdout, /would publish/i, "a failed fetch must not masquerade as would-publish");
    } finally {
      cleanup(w);
    }
  });

  it("sd sync -n against a missing upstream branch reports a pending publish, not up-to-date", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      assert.equal(git(["checkout", "-q", "-b", "feature"], a.dir, a.home).status, 0);
      appendCommit(a, "lA\n");

      const preview = await sd(["sync", "-n"], a.dir, a.home);
      assert.equal(preview.status, 0, `sync -n failed: ${preview.stderr}`);
      const previewRec = JSON.parse(preview.stdout).data[0];
      assert.equal(previewRec.status, "preview");
      assert.ok(previewRec.ahead >= 1, `expected ahead>=1, got ${JSON.stringify(previewRec)}`);
      assert.notEqual(previewRec.status, "up-to-date", "a missing upstream must not report up-to-date");
      assert.equal(
        git(["--git-dir", w.remote, "rev-parse", "--verify", "-q", "feature"], w.remote).status,
        1,
        "preview must not create the upstream branch",
      );

      const sync = await sd(["sync"], a.dir, a.home);
      assert.equal(sync.status, 0, `sync failed: ${sync.stderr}`);
      assert.equal(
        git(["--git-dir", w.remote, "rev-parse", "--verify", "-q", "feature"], w.remote).status,
        0,
        "sync must publish the previously missing branch",
      );
    } finally {
      cleanup(w);
    }
  });

  it("preview on an unborn branch mirrors the real no-commits failure", async () => {
    const w = newWorld("l0\n");
    try {
      const f = freshRepo(w.root, w.remote, "f");

      const real = await sd(["pull"], f.dir, f.home);
      assert.notEqual(real.status, 0, "real pull on an unborn branch must error");
      assert.match(JSON.parse(real.stdout).error, /no commits/i);

      for (const verb of [["pull", "-n"], ["sync", "-n"]]) {
        const out = await sd(verb, f.dir, f.home);
        assert.notEqual(out.status, 0, `${verb.join(" ")} on an unborn branch must error`);
        const err = JSON.parse(out.stdout);
        assert.match(err.error, /no commits/i);
        assert.equal(err.ok, false, "unborn preview is an error envelope, not a progress report");
      }
    } finally {
      cleanup(w);
    }
  });

  it("sd pull omits the pushed field in machine output; sd sync keeps it", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      appendCommit(a, "lA\n");

      const pull = JSON.parse((await sd(["pull"], a.dir, a.home)).stdout);
      assert.equal(pull.ok, true);
      assert.ok(!Object.prototype.hasOwnProperty.call(pull.data[0], "pushed"), "sd pull must omit pushed");

      const sync = JSON.parse((await sd(["sync"], a.dir, a.home)).stdout);
      assert.equal(sync.ok, true);
      assert.ok(Object.prototype.hasOwnProperty.call(sync.data[0], "pushed"), "sd sync must keep pushed");
      assert.equal(sync.data[0].pushed, true, "sync published the ahead commit");
    } finally {
      cleanup(w);
    }
  });
});

type SdResult = Awaited<ReturnType<TestRepo["runSd"]>>;
type SdScalar = string | number | boolean | undefined;
type SdRecord = Record<string, SdScalar>;

interface OpenedData {
  changelists: Array<{ cl: string; description?: string; files: SdRecord[] }>;
  conflicts: Array<{ path: string; cls: string[] }>;
}

function parseOpened(res: SdResult): OpenedData {
  assert.equal(res.stderr, "", `sd emitted stderr: ${res.stderr}`);
  const j = JSON.parse(res.stdout) as { ok: boolean; data: OpenedData };
  assert.equal(j.ok, true, res.stdout);
  return j.data;
}

function openedFiles(res: SdResult): Array<SdRecord & { cl: string }> {
  return parseOpened(res).changelists.flatMap((c) => c.files.map((f) => ({ ...f, cl: c.cl })));
}

describe("concurrency / parallel workspace writers, different files", () => {
  it("two parallel reopen on different files both succeed and persist", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      r.writeFile("a.txt", "a-edited\n");
      r.writeFile("b.txt", "b-edited\n");
      const [resA, resB] = await Promise.all([
        r.runSdAsync(["reopen", "-c", "cl-a", "a.txt"]),
        r.runSdAsync(["reopen", "-c", "cl-b", "b.txt"]),
      ]);
      assert.equal(resA.status, 0, `reopen a failed: ${resA.stderr}`);
      assert.equal(resB.status, 0, `reopen b failed: ${resB.stderr}`);
      const files = openedFiles(await r.runSd(["opened", "-a"]));
      assert.ok(files.some((f) => f.path === "a.txt"), `a.txt missing from opened data: ${JSON.stringify(files)}`);
      assert.ok(files.some((f) => f.path === "b.txt"), `b.txt missing from opened data: ${JSON.stringify(files)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / parallel workspace writers, same file", () => {
  it("two parallel auto-discovery runs leave exactly one opened entry", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.writeFile("a.txt", "a-edited\n");
      const [resA, resB] = await Promise.all([
        r.runSdAsync(["opened"]),
        r.runSdAsync(["opened"]),
      ]);
      const oks = [resA, resB].filter((x) => x.status === 0).length;
      assert.ok(oks >= 1, `both runs failed: ${resA.stderr} | ${resB.stderr}`);
      const files = openedFiles(await r.runSd(["opened"]));
      const matches = files.filter((f) => f.path === "a.txt").length;
      assert.equal(matches, 1,
        `parallel discovery produced ${matches} entries for a.txt: ${JSON.stringify(files)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / parallel submit same CL", () => {
  it("parallel submit of the same CL: one succeeds, one fails cleanly", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("submit-race");
      await r.open("edit", ["a.txt"], { cl, content: "edited\n" });
      const [r1, r2] = await Promise.all([
        r.runSdAsync(["submit", "-c", cl]),
        r.runSdAsync(["submit", "-c", cl]),
      ]);
      const successes = [r1, r2].filter((x) => x.status === 0).length;
      assert.equal(successes, 1,
        `expected exactly 1 success, got ${successes}: r1=${r1.status} r2=${r2.status} stderr1=${r1.stderr} stderr2=${r2.stderr}`);
      const failing = [r1, r2].find((x) => x.status !== 0)!;
      assert.notEqual(failing.status, 2,
        `losing submit crashed internally: ${failing.stderr}`);
      const pending = parseOpened(await r.runSd(["opened"]));
      const clRecord = pending.changelists.find((c) => c.cl === cl);
      assert.ok(clRecord !== undefined, `CL ${cl} missing from pending: ${JSON.stringify(pending.changelists)}`);
      assert.equal(clRecord.files.length, 0,
        `submitted CL still has files: ${JSON.stringify(clRecord)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / stale lock", () => {
  it("recovers from a lock left over by a crashed prior sd process", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["opened"]);
      const repoDir = r.workspaceRepoDir();
      const wtDir = path.join(repoDir, "worktrees", "main");
      fs.mkdirSync(wtDir, { recursive: true });
      const lockTargetFile = path.join(wtDir, ".lock");
      if (!fs.existsSync(lockTargetFile)) {
        fs.writeFileSync(lockTargetFile, "");
      }
      const lockDir = `${lockTargetFile}.lock`;
      if (!fs.existsSync(lockDir)) {
        fs.mkdirSync(lockDir);
      }
      const old = new Date(Date.now() - 5 * 60 * 1000);
      fs.utimesSync(lockDir, old, old);
      const next = await r.open("edit", ["a.txt"]);
      assert.notEqual(next.status, 2, `internal error with stale lock: ${next.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / atomic write", () => {
  it("pending.json is never observed in a partial-write state by a parallel reader", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: Array.from({ length: 5 }, (_, i) => [`f${i}.txt`, `${i}\n`, `c${i}`] as [string, string, string]),
    });
    try {
      await r.open("edit", ["f0.txt"]);
      const pendingPath = r.workspacePendingPath();
      for (let i = 1; i < 5; i++) {
        r.writeFile(`f${i}.txt`, `${i}-edited\n`);
      }
      let corrupt = 0;
      let reads = 0;
      const readerStop = { stop: false };
      const reader = (async () => {
        while (!readerStop.stop) {
          try {
            const raw = await fs.promises.readFile(pendingPath, "utf8");
            reads++;
            if (raw.length > 0) {
              try {
                JSON.parse(raw);
              } catch {
                corrupt++;
              }
            }
          } catch {
            // File may briefly not exist during rename on some filesystems.
          }
        }
      })();
      const edits: Promise<unknown>[] = [];
      for (let i = 1; i < 5; i++) {
        edits.push(r.runSdAsync(["reopen", "-c", `c${i}`, `f${i}.txt`]));
      }
      await Promise.all(edits);
      readerStop.stop = true;
      await reader;
      assert.equal(corrupt, 0,
        `${corrupt} corrupt reads observed over ${reads} reads of pending.json`);
    } finally {
      r.destroy();
    }
  });
});

describe("sd pull writes the conflict record before the worktree markers", () => {
  it("the record is on disk while the markers are not yet flushed (crash-atomic ordering)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    let release: (() => void) | null = null;
    try {
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);
      await r.runSd(["stream", "default"]);
      await r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);
      await r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
      const workspace = r.workspaceRepoDir();
      const barrier = path.join(workspace, ".conflict-barrier");
      const conflictsJson = path.join(r.workspaceWorktreeDir(), "conflicts.json");
      const confTxt = path.join(r.cwd, "conf.txt");

      fs.writeFileSync(barrier, "");
      const child = r.spawnSdRaw(["pull"]);
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      const recorded = await pollUntil(() => {
        if (!fs.existsSync(conflictsJson)) {
          return false;
        }
        const s = JSON.parse(fs.readFileSync(conflictsJson, "utf8")) as { conflicts: Array<{ path: string }> };
        return s.conflicts.some((c) => c.path === "conf.txt");
      }, 20_000);
      assert.ok(recorded, "conf.txt is recorded in conflicts.json while reconcile is frozen");

      const live = fs.existsSync(confTxt) ? fs.readFileSync(confTxt, "utf8") : "";
      assert.ok(!live.includes("<<<<<<<"), "worktree markers are NOT yet present at the barrier");

      release();
      release = null;
      const done = await pollUntil(() => child.exitCode !== null, 20_000);
      assert.ok(done, "pull completed after the barrier was lifted");
      assert.ok(fs.readFileSync(confTxt, "utf8").includes("<<<<<<<"), "markers are flushed once reconcile completes");
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});

describe("a concurrent reader cannot finalize a file mid-reconcile", () => {
  it("sd pack run during a frozen reconcile waits, then refuses the now-recorded conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    let release: (() => void) | null = null;
    try {
      await r.runSd(["stream", "feature-x"]);
      await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
      assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);
      await r.runSd(["stream", "default"]);
      await r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
      assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);
      await r.runSd(["stream", "feature-x"]);
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
      const workspace = r.workspaceRepoDir();
      const barrier = path.join(workspace, ".conflict-barrier");

      fs.writeFileSync(barrier, "");
      const pull = r.spawnSdRaw(["pull"]);
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };
      const conflictsJson = path.join(r.workspaceWorktreeDir(), "conflicts.json");
      const reached = await pollUntil(() => {
        if (!fs.existsSync(conflictsJson)) {
          return false;
        }
        const s = JSON.parse(fs.readFileSync(conflictsJson, "utf8")) as { conflicts: Array<{ path: string }> };
        return s.conflicts.some((c) => c.path === "conf.txt");
      }, 20_000);
      assert.ok(reached, "reconcile recorded the conflict and reached the barrier holding the lock");

      const packChild = r.spawnSdRaw(["pack", "default", "-o", r.abs("out.dpk")]);
      let packResult: RunResult | null = null;
      const chunks: Buffer[] = [];
      const errChunks: Buffer[] = [];
      packChild.stdout?.on("data", (d: Buffer) => chunks.push(d));
      packChild.stderr?.on("data", (d: Buffer) => errChunks.push(d));
      packChild.on("close", (code) => {
        packResult = { status: code ?? 0, stdout: Buffer.concat(chunks).toString(), stderr: Buffer.concat(errChunks).toString() };
      });

      release();
      release = null;
      const pullDone = await pollUntil(() => pull.exitCode !== null, 20_000);
      assert.ok(pullDone, "pull finished");
      const packDone = await pollUntil(() => packResult !== null, 20_000);
      assert.ok(packDone, "pack finished after the lock freed");
      assert.notEqual(packResult!.status, 0, "pack refused the conflicted CL");
      assert.match(`${packResult!.stdout}\n${packResult!.stderr}`, /conflict|resolve/i);
      assert.equal(fs.existsSync(r.abs("out.dpk")), false, "still no artifact: pack refused");
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});

describe("submit is resilient to crashing between the commit and the pending cleanup", () => {
  it("self-heals a committed-but-uncleaned changelist on the next command", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      await r.open("edit", ["m.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl1", "m.txt"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit m"]);

      const committed = await pollUntil(
        () => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead,
        20_000,
      );
      assert.ok(committed, "submit committed and reached the barrier");

      const wsLockDir = path.join(r.workspaceRepoDir(), ".lock.lock");
      assert.ok(
        await pollUntil(() => !fs.existsSync(wsLockDir), 20_000),
        "submit released the workspace lock and parked at the barrier",
      );

      child.kill("SIGKILL");
      assert.ok(
        await pollUntil(() => child.exitCode !== null || child.signalCode !== null, 20_000),
        "submit process ended",
      );
      release();
      release = null;

      const submitLock = path.join(r.workspaceWorktreeDir(), "submit-atomic", ".lock.lock");
      fs.rmSync(submitLock, { recursive: true, force: true });

      assert.equal(r.runGit(["show", "HEAD:m.txt"]).stdout, "v2\n", "m.txt was committed");
      const openedRes = await r.runSdRaw(["opened"]);
      assert.equal(
        openedRes.status,
        0,
        `sd opened must succeed after a crashed submit: status=${openedRes.status} stderr=${openedRes.stderr} stdout=${openedRes.stdout}`,
      );
      const opened = JSON.parse(openedRes.stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      const ghost = opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt");
      assert.ok(!ghost, `m.txt must not stay opened after a crashed submit: ${JSON.stringify(opened.data)}`);
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});

describe("submit does not leave a ghost-opened entry after a concurrent reopen", () => {
  it("prunes a whole-file submission from the CL it was moved into mid-submit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      await r.open("edit", ["m.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl1", "m.txt"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit m"]);

      const committed = await pollUntil(
        () => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead,
        20_000,
      );
      assert.ok(committed, "submit committed and reached the barrier");

      assert.equal((await r.runSd(["change", "cl2"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl2", "m.txt"])).status, 0);

      release();
      release = null;
      assert.ok(await pollUntil(() => child.exitCode !== null, 20_000), "submit finished");
      assert.equal(child.exitCode, 0, "submit exited cleanly");

      assert.equal(r.runGit(["show", "HEAD:m.txt"]).stdout, "v2\n", "m.txt was committed");
      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      const ghost = opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt");
      assert.ok(!ghost, `m.txt must not stay opened after submit: ${JSON.stringify(opened.data)}`);
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });

  it("prunes a split file whose chunks were ALL owned by the submitting CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "a\nb\nc\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      fs.writeFileSync(path.join(r.cwd, "m.txt"), "A\nB\nC\n");
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", "cl1", "m.txt:1-3"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };
      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit all chunks"]);
      assert.ok(
        await pollUntil(() => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead, 20_000),
        "submit committed and reached the barrier",
      );

      assert.equal((await r.runSd(["change", "cl2"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl2", "m.txt"])).status, 0);
      release();
      release = null;
      assert.ok(await pollUntil(() => child.exitCode !== null, 20_000), "submit finished");
      assert.equal(child.exitCode, 0, "submit exited cleanly");

      assert.equal(r.runGit(["show", "HEAD:m.txt"]).stdout, "A\nB\nC\n", "full post-image committed");
      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> } };
      assert.ok(
        !opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt"),
        `consumed file must not stay opened: ${JSON.stringify(opened.data)}`,
      );
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });

  it("keeps a file re-edited after the commit, not silently dropping new work", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      await r.open("edit", ["m.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl1", "m.txt"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };
      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit v2"]);
      assert.ok(
        await pollUntil(() => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead, 20_000),
        "submit committed and reached the barrier",
      );

      fs.writeFileSync(path.join(r.cwd, "m.txt"), "v3\n");
      assert.equal((await r.runSd(["change", "cl2"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl2", "m.txt"])).status, 0);
      release();
      release = null;
      assert.ok(await pollUntil(() => child.exitCode !== null, 20_000), "submit finished");
      assert.equal(child.exitCode, 0, "submit exited cleanly");

      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      const entry = opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt");
      assert.ok(entry, "the re-edited file must stay opened (new work, not stale)");
      assert.equal(fs.readFileSync(path.join(r.cwd, "m.txt"), "utf8"), "v3\n", "new content preserved");
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});

describe("sd revert / real-git fixtures", () => {
  it("merge commit (multiple parents) is rejected", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runGit(["checkout", "-q", "-b", "feature"]);
      r.writeFile("b.txt", "b\n");
      r.runGit(["add", "b.txt"]);
      r.runGit(["commit", "-qm", "feat"]);
      r.runGit(["checkout", "-q", "main"]);
      r.runGit(["merge", "--no-ff", "-m", "merge", "feature"]);
      const mergeSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const revert = await r.runSd(["revert", mergeSha]);
      assert.notEqual(revert.status, 0);
      assert.match(json(revert).error ?? "", /merge|multiple parents/i);
    } finally {
      r.destroy();
    }
  });

  it("stale sha (commit no longer in git) → clean error, not crash", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const cl = await seedAndSubmit(r, "a.txt", "b\n", "real");
      const sha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["reset", "--hard", "HEAD~1"]);
      r.runGit(["reflog", "expire", "--expire=now", "--all"]);
      r.runGit(["gc", "--prune=now", "--quiet"]);
      const revert = await r.runSd(["revert", cl || sha]);
      assert.notEqual(revert.status, 0);
      assert.match(json(revert).error ?? "", /not found|missing|unknown|object|not opened/i, `expected stale-sha error, got: ${revert.stdout}`);
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / exec mode", () => {
  it("preserves the executable bit through shelve+unshelve", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["script.sh", "#!/bin/sh\necho hi\n", "first"]] });
    try {
      r.runGit(["update-index", "--chmod=+x", "script.sh"]);
      r.runGit(["commit", "-qm", "chmod +x"]);
      const src = await r.newCl("shelf-src");
      await r.open("edit", ["script.sh"], { cl: src, content: "#!/bin/sh\necho changed\n" });
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      await r.runSd(["revert", "script.sh"]);
      r.runGit(["checkout", "--", "script.sh"]);
      const dst = await r.newCl("shelf-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      r.runGit(["add", "script.sh"]);
      const mode = r.runGit(["ls-files", "-s", "script.sh"]).stdout.split(/\s+/)[0];
      assert.equal(mode, "100755",
        `exec bit lost across shelve: index mode is ${mode}, expected 100755`);
    } finally {
      r.destroy();
    }
  });
});

function json(res: { stdout: string }): { error?: string } {
  return JSON.parse(res.stdout);
}

async function seedAndSubmit(r: TestRepo, rel: string, content: string, desc: string): Promise<string> {
  const ed = await r.open("edit", [rel], { content });
  assert.equal(ed.status, 0, ed.stderr);
  const sub = await r.runSd(["submit", "-d", desc]);
  assert.equal(sub.status, 0, sub.stdout);
  return (JSON.parse(sub.stdout).data[0] as { cl: string }).cl;
}

const sleep = (ms: number) => new Promise((res) => setTimeout(res, ms));
async function pollUntil(pred: () => boolean, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (pred()) {
      return true;
    }
    await sleep(25);
  }
  return pred();
}
