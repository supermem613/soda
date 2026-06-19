// E2E scenarios for sidecar concurrency.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("concurrency / parallel sd edit", () => {
  it("two parallel sd edit on different files both succeed and persist", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      const [resA, resB] = await Promise.all([
        r.runSdAsync(["edit", "a.txt"]),
        r.runSdAsync(["edit", "b.txt"]),
      ]);
      assert.equal(resA.status, 0, `edit a failed: ${resA.stderr}`);
      assert.equal(resB.status, 0, `edit b failed: ${resB.stderr}`);
      const opened = r.runSd(["opened"]).stdout;
      assert.match(opened, /a\.txt/);
      assert.match(opened, /b\.txt/);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / parallel sd edit same file", () => {
  it("two parallel sd edit on the same file leave exactly one opened entry", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const [resA, resB] = await Promise.all([
        r.runSdAsync(["edit", "a.txt"]),
        r.runSdAsync(["edit", "a.txt"]),
      ]);
      // One must succeed; the other may succeed (idempotent) or refuse
      // (already opened). Neither outcome should produce duplicate entries.
      const oks = [resA, resB].filter((x) => x.status === 0).length;
      assert.ok(oks >= 1, `both edits failed: ${resA.stderr} | ${resB.stderr}`);
      const opened = r.runSd(["opened"]).stdout;
      const matches = (opened.match(/a\.txt/g) ?? []).length;
      assert.equal(matches, 1,
        `parallel edits produced ${matches} entries for a.txt: ${opened}`);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / parallel submit same CL", () => {
  it("parallel submit of the same CL: one succeeds, one fails cleanly", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "edited\n");
      const cl = r.newCl("submit-race");
      // Discard the default-CL open and re-open directly into the numbered CL
      // so submit -c has files to push.
      r.runSd(["revert", "a.txt"]);
      r.runSd(["edit", "-c", cl, "a.txt"]);
      r.writeFile("a.txt", "edited\n");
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
      const pending = r.runSd(["opened"]).stdout;
      const clLine = pending.split("\n").find((l) => l.includes(cl));
      assert.ok(clLine !== undefined, `CL ${cl} missing from pending: ${pending}`);
      assert.match(clLine!, /0 file\(s\)/,
        `submitted CL still has files: ${clLine}`);
    } finally {
      r.destroy();
    }
  });
});

describe("concurrency / stale lock", () => {
  it("recovers from a lock left over by a crashed prior sd process", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // Prime sidecar layout.
      r.runSd(["opened"]);
      // proper-lockfile uses mkdir of "<target>.lock" as the atomic primitive,
      // and detects staleness via the dir's mtime. Create such a dir with an
      // old mtime to simulate a crashed prior sd.
      const repoDir = r.sidecarRepoDir();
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
      const next = r.runSd(["edit", "a.txt"]);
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
      r.runSd(["edit", "f0.txt"]);
      const pendingPath = r.sidecarPendingPath();
      // Run many parallel sd edits while continuously reading pending.json.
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
        edits.push(r.runSdAsync(["edit", `f${i}.txt`]));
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
