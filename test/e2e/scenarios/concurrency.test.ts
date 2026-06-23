// E2E scenarios for workspace concurrency.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type SdResult = ReturnType<TestRepo["runSd"]>;
type SdScalar = string | number | boolean | undefined;
type SdRecord = Record<string, SdScalar>;

interface Envelope {
  ok: boolean;
  command: string;
  data: SdRecord[];
  error?: string;
  hint?: string;
}

interface OpenedFile extends SdRecord {
  kind: "file";
  path: string;
}

interface ChangelistRecord extends SdRecord {
  kind: "changelist";
  cl: string;
  fileCount: number;
}

function parseSd(res: SdResult): Envelope {
  assert.equal(res.stderr, "", `sd emitted stderr: ${res.stderr}`);
  return JSON.parse(res.stdout) as Envelope;
}

function isOpenedFile(record: SdRecord): record is OpenedFile {
  return record.kind === "file" && typeof record.path === "string";
}

function isChangelistRecord(record: SdRecord): record is ChangelistRecord {
  return record.kind === "changelist" && typeof record.cl === "string" && typeof record.fileCount === "number";
}

function openedFiles(res: SdResult): OpenedFile[] {
  const j = parseSd(res);
  assert.equal(j.ok, true, res.stdout);
  return j.data.filter(isOpenedFile);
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
      const files = openedFiles(r.runSd(["opened", "-a"]));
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
      // One must succeed; both may (idempotent discovery). Neither outcome
      // should produce duplicate entries.
      const oks = [resA, resB].filter((x) => x.status === 0).length;
      assert.ok(oks >= 1, `both runs failed: ${resA.stderr} | ${resB.stderr}`);
      const files = openedFiles(r.runSd(["opened"]));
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
      const cl = r.newCl("submit-race");
      r.open("edit", ["a.txt"], { cl, content: "edited\n" });
      const [r1, r2] = await Promise.all([
        r.runSdAsync(["submit", "-c", cl]),
        r.runSdAsync(["submit", "-c", cl]),
      ]);
      const successes = [r1, r2].filter((x) => x.status === 0).length;
      assert.equal(successes, 1,
        `expected exactly 1 success, got ${successes}: r1=${r1.status} r2=${r2.status} stderr1=${r1.stderr} stderr2=${r2.stderr}`);
      // Failing one must have a clear non-internal error (status 1, not 2).
      const failing = [r1, r2].find((x) => x.status !== 0)!;
      assert.notEqual(failing.status, 2,
        `losing submit crashed internally: ${failing.stderr}`);
      // After the race, the CL still exists in pending but with 0 files
      // (submit clears the file list but doesn't auto-delete the CL).
      const pending = parseSd(r.runSd(["opened"]));
      assert.equal(pending.ok, true, JSON.stringify(pending));
      const clRecord = pending.data.find((x) => isChangelistRecord(x) && x.cl === cl);
      assert.ok(clRecord !== undefined, `CL ${cl} missing from pending: ${JSON.stringify(pending.data)}`);
      assert.equal(clRecord.fileCount, 0,
        `submitted CL still has files: ${JSON.stringify(clRecord)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / stale lock", () => {
  it("recovers from a lock left over by a crashed prior sd process", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // Prime workspace layout.
      r.runSd(["opened"]);
      // proper-lockfile uses mkdir of "<target>.lock" as the atomic primitive,
      // and detects staleness via the dir's mtime. Create such a dir with an
      // old mtime to simulate a crashed prior sd.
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
      // Next sd call should succeed even with the stale lock present
      // (proper-lockfile honors `stale: 30000`).
      const next = r.open("edit", ["a.txt"]);
      assert.notEqual(next.status, 2, `internal error with stale lock: ${next.stderr}`);
      // Should not hang either — sync call returned. If it returned status
      // !=0 that's still acceptable (idempotent edit may succeed or refuse).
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
      // Prime pending.
      r.open("edit", ["f0.txt"]);
      const pendingPath = r.workspacePendingPath();
      // Run many parallel workspace writers (each reopen triggers an
      // auto-discovery write plus a CL-move write) while continuously
      // reading pending.json.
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
            // Empty content during atomic-rename window is acceptable, but
            // partial JSON should not be observable.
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
