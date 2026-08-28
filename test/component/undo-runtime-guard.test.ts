import { strict as assert } from "node:assert";
import { fs, getHostFs, setHostFs, type HostFs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";
import { isRuntimeFunction, isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

import { TestRepo } from "./harness.js";
import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";

type JournalRecord =
  | { type: "begin"; eventId: string; command: string; undo?: { eligible: boolean; reason?: string } }
  | { type: "end"; eventId: string; undo?: { eligible: boolean; reason?: string } };

function readJournalRecords(repo: TestRepo): JournalRecord[] {
  let dir: string;
  try {
    dir = path.join(repo.workspaceRepoDir(), "journal");
  } catch {
    return [];
  }
  try {
    return fs
      .readdirSync(dir)
      .filter((name) => name.endsWith(".ndjson"))
      .sort()
      .flatMap((name) =>
        fs
          .readFileSync(path.join(dir, name), "utf8")
          .split(/\r?\n/)
          .filter(Boolean)
          .flatMap((line): JournalRecord[] => {
            try {
              const parsed = /* SAFETY: asserted as JournalRecord. */ JSON.parse(line) as JournalRecord;
              return parsed.type === "begin" || parsed.type === "end" ? [parsed] : [];
            } catch {
              return [];
            }
          }),
      );
  } catch {
    return [];
  }
}

function assertUndoMeta(record: JournalRecord, command: string): void {
  assert.ok(record.undo, `${command} ${record.type} record missing undo metadata`);
  assert.equal(runtimeTypeName(record.undo?.eligible), "boolean", `${command} ${record.type} record should set undo.eligible`);
  if (record.undo?.eligible === false) {
    assert.equal(runtimeTypeName(record.undo.reason), "string", `${command} ${record.type} record should explain non-undoable state`);
    assert.ok(record.undo.reason!.length > 0, `${command} ${record.type} record should include a non-empty undo reason`);
  }
}

describe("undo runtime guards", () => {
  it("records vdiff journal events as non-undoable inspection events", async () => {
    const repo = new TestRepo({ seed: [["README.md", "# seeded\n", "seed README"]] });
    try {
      const result = await repo.runSd(["vdiff", "-o", "vdiff-guard.html"]);
      assert.equal(result.status, 0, result.stderr || result.stdout);

      const records = readJournalRecords(repo);
      const begin = records.find((record) => record.type === "begin" && record.command === "vdiff");
      assert.ok(begin, "vdiff command should create a journal begin record");
      assert.equal(begin.undo?.eligible, false);
      assert.match(begin.undo?.reason ?? "", /non-undoable/i);
      const end = records.find((record) => record.type === "end" && record.eventId === begin.eventId);
      assert.ok(end, "vdiff command should create a matching journal end record");
      assert.equal(end.undo?.eligible, false);
      assert.match(end.undo?.reason ?? "", /non-undoable/i);
    } finally {
      repo.destroy();
    }
  });

  it("warns when undo snapshot capture fails and records forensic undo metadata", async () => {
    const repo = new TestRepo({ seed: [["README.md", "# seeded\n", "seed README"]] });
    try {
      const init = await repo.runSd(["init", "undo-guard-sample"]);
      assert.equal(init.status, 0, `init should succeed; stderr: ${init.stderr}`);

      fs.mkdirSync(path.join(repo.cwd, ".sd", "journal"), { recursive: true });
      fs.rmSync(path.join(repo.cwd, ".sd", "journal", "undo"), { recursive: true, force: true });
      fs.writeFileSync(path.join(repo.cwd, ".sd", "journal", "undo"), "blocked", "utf8");
      fs.writeFileSync(path.join(repo.cwd, "README.md"), "# changed\n", "utf8");

      const command = "revert";
      const result = await repo.runSd([command, "README.md"]);
      assert.equal(result.status, 0, `${command} should still succeed; stderr: ${result.stderr}`);
      assert.match(result.stderr, /undo/i, "expected warning to mention undo");
      assert.match(result.stderr, /(capture|forensic|evidence)/i, "expected warning to mention undo capture or forensic evidence");
      assert.match(result.stderr, /(eventid|event id|command)/i, "expected warning to mention an eventId or command");

      const records = readJournalRecords(repo);
      const begin = records.find((record) => record.type === "begin" && record.command === command);
      assert.ok(begin, `${command} command should create a journal begin record`);
      assertUndoMeta(begin, command);
      const end = records.find((record) => record.type === "end" && record.eventId === begin.eventId);
      assert.ok(end, `${command} command should create a matching journal end record`);
      assertUndoMeta(end, command);
    } finally {
      repo.destroy();
    }
  });

  it("warns when automatic undo retention cannot remove an evicted snapshot", async () => {
    const repo = new TestRepo({ seed: [["README.md", "# seeded\n", "seed README"]] });
    const memFs = getHostFs();
    try {
      assert.equal((await repo.runSd(["init", "undo-retention-warning"])).status, 0);
      assert.equal((await repo.runSd(["config", "set", "journal.undo.maxEntries", "1"])).status, 0);
      assert.equal((await repo.runSd(["config", "set", "journal.undo.minEntries", "1"])).status, 0);

      fs.writeFileSync(path.join(repo.cwd, "README.md"), "# first change\n", "utf8");
      assert.equal((await repo.runSd(["revert", "README.md"])).status, 0);

      // The snapshot the retention sweep will evict belongs to this first
      // revert. Scope the injected failure to that directory so the sweep is
      // what trips it, rather than any snapshot write the next command makes
      // for its own event.
      const evictedEventId = readUndoHistory(repoWorkspaceDir(repo.cwd)).undo.at(-1)?.eventId;
      assert.ok(evictedEventId, "the first revert should be undoable");

      const snapshotRoot = path.join(repo.workspaceRepoDir(), "journal", "undo", "snapshots");
      let cleanupFailed = false;
      const failingFs = /* SAFETY: asserted as HostFs. */ new Proxy(memFs, {
        get(target, prop, _receiver) {
          const value = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
          if (!isRuntimeFunction(value)) {
            return value;
          }
          return (...args: unknown[]) => {
            if (
              prop === "rmSync"
              && isRuntimeString(args[0])
              && path.resolve(args[0]).startsWith(`${path.resolve(snapshotRoot)}${path.sep}`)
              && path.basename(path.resolve(args[0])).startsWith(evictedEventId)
              && fs.existsSync(args[0])
              && !cleanupFailed
            ) {
              cleanupFailed = true;
              const error = /* SAFETY: asserted as NodeJS.ErrnoException. */ new Error("EACCES: injected undo retention cleanup failure") as NodeJS.ErrnoException;
              error.code = "EACCES";
              throw error;
            }
            return Function.prototype.apply.call(value, target, args);
          };
        },
      }) as HostFs;

      fs.writeFileSync(path.join(repo.cwd, "README.md"), "# second change\n", "utf8");
      setHostFs(failingFs);
      const result = await repo.runSd(["revert", "README.md"]);
      setHostFs(memFs);

      assert.equal(result.status, 0, result.stderr || result.stdout);
      assert.equal(cleanupFailed, true, "the injected retention cleanup failure fired");
      assert.match(result.stderr, /undo retention left reclaimable snapshots/i);
      const cleanupRecord = readJournalRecords(repo)
        .filter((record) => record.type === "end")
        .reverse()
        .find((record) => record.undo?.reason?.includes("undo retention left reclaimable snapshots"));
      assert.ok(cleanupRecord, "the journal end record preserves the retention cleanup failure");
    } finally {
      setHostFs(memFs);
      repo.destroy();
    }
  });
});
