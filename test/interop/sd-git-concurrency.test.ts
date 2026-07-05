import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { cliPath, makeEnv, mkTempDir, runGit, runProcess, runSd, type RunResult } from "./support/real-interop.js";

type SdResult = RunResult;
type SdScalar = string | number | boolean | undefined;
type SdRecord = Record<string, SdScalar>;

interface OpenedData {
  changelists: Array<{ cl: string; description?: string; files: SdRecord[] }>;
  conflicts: Array<{ path: string; cls: string[] }>;
}

interface RepoHarness {
  root: string;
  home: string;
  env: NodeJS.ProcessEnv;
  git: (args: string[]) => Promise<RunResult>;
  sd: (args: string[]) => Promise<RunResult>;
  writeFile: (relPath: string, content: string) => void;
  destroy: () => void;
  abs: (relPath: string) => string;
  workspaceRepoDir: () => string;
  workspaceWorktreeDir: () => string;
  workspacePendingPath: () => string;
}

function writeRepoFile(root: string, relPath: string, content: string): void {
  const fullPath = join(root, relPath);
  mkdirSync(dirname(fullPath), { recursive: true });
  writeFileSync(fullPath, content);
}

async function createRepo(seed: Array<[string, string, string]> = []): Promise<RepoHarness> {
  const repoRoot = mkTempDir("soda-real-concurrency-repo-");
  const home = mkTempDir("soda-real-concurrency-home-");
  const env = makeEnv(home);

  const git = async (args: string[]) => runGit(args, repoRoot, env);
  const sd = async (args: string[]) => runSd(args, repoRoot, env);

  await git(["init"]);
  await git(["config", "user.name", "Test User"]);
  await git(["config", "user.email", "test@example.com"]);
  await git(["checkout", "-b", "main"]);

  for (const [relPath, content, message] of seed) {
    writeRepoFile(repoRoot, relPath, content);
    await git(["add", relPath]);
    await git(["commit", "-qm", message]);
  }

  const init = await runSd(["init"], repoRoot, env);
  assert.equal(init.status, 0, `sd init failed: ${init.stderr || init.stdout}`);

  return {
    root: repoRoot,
    home,
    env,
    git,
    sd,
    writeFile: (relPath, content) => {
      writeRepoFile(repoRoot, relPath, content);
    },
    destroy: () => {
      rmSync(repoRoot, { recursive: true, force: true });
      rmSync(home, { recursive: true, force: true });
    },
    abs: (relPath) => join(repoRoot, relPath),
    workspaceRepoDir: () => join(repoRoot, ".sd"),
    workspaceWorktreeDir: () => {
      const defaultWorktreeDir = join(repoRoot, ".sd", "worktrees", "main");
      if (existsSync(defaultWorktreeDir)) {
        return defaultWorktreeDir;
      }
      const worktreesDir = join(repoRoot, ".sd", "worktrees");
      const entries = readdirSync(worktreesDir);
      return join(worktreesDir, entries[0]);
    },
    workspacePendingPath: () => join(repoRoot, ".sd", "worktrees", "main", "pending.json"),
  };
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

function spawnSd(repo: RepoHarness, args: string[]): Promise<RunResult> {
  return runProcess(process.execPath, [cliPath, ...args], repo.root, repo.env);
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

if (process.env.SODA_TEST_PAL === "production") {
  describe("concurrency / parallel workspace writers, different files", () => {
    it("two parallel reopen on different files both succeed and persist", async () => {
      const r = await createRepo([
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ]);
      try {
        r.writeFile("a.txt", "a-edited\n");
        r.writeFile("b.txt", "b-edited\n");
        const [resA, resB] = await Promise.all([
          r.sd(["reopen", "-c", "cl-a", "a.txt"]),
          r.sd(["reopen", "-c", "cl-b", "b.txt"]),
        ]);
        assert.equal(resA.status, 0, `reopen a failed: ${resA.stderr}`);
        assert.equal(resB.status, 0, `reopen b failed: ${resB.stderr}`);
        const files = openedFiles(await r.sd(["opened", "-a"]));
        assert.ok(files.some((f) => f.path === "a.txt"), `a.txt missing from opened data: ${JSON.stringify(files)}`);
        assert.ok(files.some((f) => f.path === "b.txt"), `b.txt missing from opened data: ${JSON.stringify(files)}`);
      } finally {
        r.destroy();
      }
    });
  });

  describe("concurrency / parallel workspace writers, same file", () => {
    it("two parallel auto-discovery runs leave exactly one opened entry", async () => {
      const r = await createRepo([["a.txt", "a\n", "first"]]);
      try {
        r.writeFile("a.txt", "a-edited\n");
        const [resA, resB] = await Promise.all([
          r.sd(["opened"]),
          r.sd(["opened"]),
        ]);
        const oks = [resA, resB].filter((x) => x.status === 0).length;
        assert.ok(oks >= 1, `both runs failed: ${resA.stderr} | ${resB.stderr}`);
        const files = openedFiles(await r.sd(["opened"]));
        const matches = files.filter((f) => f.path === "a.txt").length;
        assert.equal(matches, 1,
          `parallel discovery produced ${matches} entries for a.txt: ${JSON.stringify(files)}`);
      } finally {
        r.destroy();
      }
    });
  });

  describe("concurrency / parallel submit same CL", () => {
    it("parallel submit of the same CL: one succeeds, one fails cleanly", async () => {
      const r = await createRepo([["a.txt", "a\n", "first"]]);
      try {
        const cl = "submit-race";
        const change = await r.sd(["change", cl]);
        assert.equal(change.status, 0, change.stderr || change.stdout);
        r.writeFile("a.txt", "edited\n");
        const opened = await r.sd(["reopen", "-c", cl, "a.txt"]);
        assert.equal(opened.status, 0, opened.stderr || opened.stdout);
        const [r1, r2] = await Promise.all([
          r.sd(["submit", "-c", cl]),
          r.sd(["submit", "-c", cl]),
        ]);
        const successes = [r1, r2].filter((x) => x.status === 0).length;
        assert.equal(successes, 1,
          `expected exactly 1 success, got ${successes}: r1=${r1.status} r2=${r2.status} stderr1=${r1.stderr} stderr2=${r2.stderr}`);
        const failing = [r1, r2].find((x) => x.status !== 0)!;
        assert.notEqual(failing.status, 2,
          `losing submit crashed internally: ${failing.stderr}`);
        const pending = parseOpened(await r.sd(["opened"]));
        const clRecord = pending.changelists.find((c) => c.cl === cl);
        assert.ok(clRecord === undefined || clRecord.files.length === 0,
          `submitted CL still has files: ${JSON.stringify(clRecord ?? pending.changelists)}`);
      } finally {
        r.destroy();
      }
    });
  });

  describe("concurrency / stale lock", () => {
    it("recovers from a lock left over by a crashed prior sd process", async () => {
      const r = await createRepo([["a.txt", "a\n", "first"]]);
      try {
        await r.sd(["change", "bootstrap"]);
        const repoDir = r.workspaceRepoDir();
        const wtDir = join(repoDir, "worktrees", "main");
        mkdirSync(wtDir, { recursive: true });
        const lockTargetFile = join(wtDir, ".lock");
        if (!existsSync(lockTargetFile)) {
          writeFileSync(lockTargetFile, "");
        }
        const lockDir = `${lockTargetFile}.lock`;
        if (!existsSync(lockDir)) {
          mkdirSync(lockDir);
        }
        const old = new Date(Date.now() - 5 * 60 * 1000);
        utimesSync(lockDir, old, old);
        r.writeFile("a.txt", "a-edited\n");
        const next = await r.sd(["reopen", "-c", "default", "a.txt"]);
        assert.notEqual(next.status, 2, `internal error with stale lock: ${next.stderr}`);
      } finally {
        r.destroy();
      }
    });
  });

  describe("concurrency / atomic write", () => {
    it("pending.json is never observed in a partial-write state by a parallel reader", async () => {
      const r = await createRepo(Array.from({ length: 5 }, (_, i) => [`f${i}.txt`, `${i}\n`, `c${i}`] as [string, string, string]));
      try {
        r.writeFile("f0.txt", "0-edited\n");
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
              const raw = await readFile(pendingPath, "utf8");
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
          edits.push(r.sd(["reopen", "-c", `c${i}`, `f${i}.txt`]));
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
    it("the record is on disk while the markers are not yet flushed (crash-atomic ordering)", async () => {
      const r = await createRepo([
        ["base.txt", "L1\n", "c1"],
        ["conf.txt", "orig\n", "c2"],
      ]);
      let release: (() => void) | null = null;
      try {
        await r.sd(["stream", "feature-x"]);
        r.writeFile("base.txt", "L1\nSTREAM\n");
        assert.equal((await r.sd(["reopen", "-c", "default", "base.txt"])).status, 0);
        assert.equal((await r.sd(["submit", "-d", "stream edit"])).status, 0);
        await r.sd(["stream", "default"]);
        r.writeFile("conf.txt", "BASE-CHANGED\n");
        assert.equal((await r.sd(["reopen", "-c", "default", "conf.txt"])).status, 0);
        assert.equal((await r.sd(["submit", "-d", "main edit"])).status, 0);
        await r.sd(["stream", "feature-x"]);
        writeFileSync(r.abs("conf.txt"), "PENDING\n");
        const workspace = r.workspaceRepoDir();
        const barrier = join(workspace, ".conflict-barrier");
        const conflictsJson = join(r.workspaceWorktreeDir(), "conflicts.json");
        const confTxt = r.abs("conf.txt");

        writeFileSync(barrier, "");
        const pull = spawnSd(r, ["pull"]);
        release = () => {
          if (existsSync(barrier)) {
            rmSync(barrier, { force: true });
          }
        };

        const recorded = await pollUntil(() => {
          if (!existsSync(conflictsJson)) {
            return false;
          }
          const s = JSON.parse(readFileSync(conflictsJson, "utf8")) as { conflicts: Array<{ path: string }> };
          return s.conflicts.some((c) => c.path === "conf.txt");
        }, 20_000);
        assert.ok(recorded, "conf.txt is recorded in conflicts.json while reconcile is frozen");

        const live = existsSync(confTxt) ? readFileSync(confTxt, "utf8") : "";
        assert.ok(!live.includes("<<<<<<<"), "worktree markers are NOT yet present at the barrier");

        release();
        release = null;
        const pullResult = await pull;
        assert.equal(pullResult.status, 0, pullResult.stderr || pullResult.stdout);
        assert.ok(readFileSync(confTxt, "utf8").includes("<<<<<<<"), "markers are flushed once reconcile completes");
      } finally {
        if (release) {
          release();
        }
        r.destroy();
      }
    });
  });

  describe("a concurrent reader cannot finalize a file mid-reconcile", () => {
    it("sd pack run during a frozen reconcile waits, then refuses the now-recorded conflict", async () => {
      const r = await createRepo([
        ["base.txt", "L1\n", "c1"],
        ["conf.txt", "orig\n", "c2"],
      ]);
      let release: (() => void) | null = null;
      try {
        await r.sd(["stream", "feature-x"]);
        r.writeFile("base.txt", "L1\nSTREAM\n");
        assert.equal((await r.sd(["reopen", "-c", "default", "base.txt"])).status, 0);
        assert.equal((await r.sd(["submit", "-d", "stream edit"])).status, 0);
        await r.sd(["stream", "default"]);
        r.writeFile("conf.txt", "BASE-CHANGED\n");
        assert.equal((await r.sd(["reopen", "-c", "default", "conf.txt"])).status, 0);
        assert.equal((await r.sd(["submit", "-d", "main edit"])).status, 0);
        await r.sd(["stream", "feature-x"]);
        writeFileSync(r.abs("conf.txt"), "PENDING\n");
        const workspace = r.workspaceRepoDir();
        const barrier = join(workspace, ".conflict-barrier");

        writeFileSync(barrier, "");
        const pull = spawnSd(r, ["pull"]);
        release = () => {
          if (existsSync(barrier)) {
            rmSync(barrier, { force: true });
          }
        };
        const conflictsJson = join(r.workspaceWorktreeDir(), "conflicts.json");
        const reached = await pollUntil(() => {
          if (!existsSync(conflictsJson)) {
            return false;
          }
          const s = JSON.parse(readFileSync(conflictsJson, "utf8")) as { conflicts: Array<{ path: string }> };
          return s.conflicts.some((c) => c.path === "conf.txt");
        }, 20_000);
        assert.ok(reached, "reconcile recorded the conflict and reached the barrier holding the lock");

        const pack = spawnSd(r, ["pack", "default", "-o", r.abs("out.dpk")]);

        release();
        release = null;
        const pullResult = await pull;
        assert.equal(pullResult.status, 0, pullResult.stderr || pullResult.stdout);
        const packResult = await pack;
        assert.notEqual(packResult.status, 0, "pack refused the conflicted CL");
        assert.match(`${packResult.stdout}\n${packResult.stderr}`, /conflict|resolve/i);
        assert.equal(existsSync(r.abs("out.dpk")), false, "still no artifact: pack refused");
      } finally {
        if (release) {
          release();
        }
        r.destroy();
      }
    });
  });
}
