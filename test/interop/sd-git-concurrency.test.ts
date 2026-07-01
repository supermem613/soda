import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable, supportsSubprocessInterop, type RunResult } from "../e2e/harness.js";

const skipAll = !distAvailable();
const skipSubprocessInterop = skipAll || !supportsSubprocessInterop()
  ? "subprocess-only interop coverage is not available in the no-subprocess harness"
  : false;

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
  it("the record is on disk while the markers are not yet flushed (crash-atomic ordering)", { skip: skipSubprocessInterop }, async () => {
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
  it("sd pack run during a frozen reconcile waits, then refuses the now-recorded conflict", { skip: skipSubprocessInterop }, async () => {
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
