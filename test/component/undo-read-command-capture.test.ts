import { strict as assert } from "node:assert";
import path from "node:path";
import { describe, it } from "node:test";
import { isRuntimeFunction } from "../../src/domain/runtime-type.js";

import { fs, getHostFs, setHostFs, type HostFs } from "../../src/platform/hostFs.js";
import { beginUndoCapture, finishUndoCapture, readUndoHistory } from "../../src/journal/undo.js";
import { previewAutoDiscoveredPending } from "../../src/reconcile/autoDiscovery.js";
import { pendingPath, repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

interface JournalBeginLike {
  type?: string;
  command?: string;
  undo?: { eligible?: boolean; reason?: string };
}

function journalRoot(repo: TestRepo): string {
  return path.join(repoWorkspaceDir(repo.cwd), "journal");
}

function readPendingRaw(repo: TestRepo): string {
  return fs.readFileSync(pendingPath(repoWorkspaceDir(repo.cwd), "main"), "utf8");
}

function undoMetaForCommand(repo: TestRepo, command: string): { eligible?: boolean; reason?: string } | undefined {
  const dir = journalRoot(repo);
  const segments = fs.readdirSync(dir).filter((name) => name.endsWith(".ndjson")).sort();
  const lines = segments.flatMap((name) => fs.readFileSync(path.join(dir, name), "utf8").split(/\r?\n/).filter(Boolean));
  for (let i = lines.length - 1; i >= 0; i--) {
    const record = /* SAFETY: asserted as JournalBeginLike. */ JSON.parse(lines[i]) as JournalBeginLike;
    if (record.type === "begin" && record.command === command) {
      return record.undo;
    }
  }
  return undefined;
}

/**
 * Each captured undo operation owns a `<eventId>-before` and `<eventId>-after`
 * directory, so the directory listing is a direct read of what capture retained.
 */
function snapshotDirs(repo: TestRepo): string[] {
  const root = path.join(journalRoot(repo), "undo", "snapshots");
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs.readdirSync(root).sort();
}

const READ_ONLY_INVOCATIONS: Array<{ name: string; args: string[] }> = [
  { name: "files", args: ["files", "a.txt"] },
  { name: "print", args: ["print", "a.txt"] },
  { name: "history", args: ["history"] },
  { name: "describe", args: ["describe", "HEAD"] },
  { name: "annotate", args: ["annotate", "a.txt"] },
  { name: "filelog", args: ["filelog", "a.txt"] },
  { name: "labels", args: ["labels"] },
  { name: "chunks", args: ["chunks"] },
  { name: "conflicts", args: ["conflicts"] },
  { name: "materialize", args: ["materialize", "a.txt"] },
];

describe("undo capture on read-only commands", () => {
  it("read-only commands skip undo capture and leave pending state intact", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\nthree\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "one\nopened\nthree\n" });
      const submitted = await repo.runSd(["submit", "-d", "seed undo history"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      // A raw worktree edit soda has not been told about, promoted into pending
      // once so the read commands below run against settled, non-empty state.
      repo.writeFile("a.txt", "one\nraw edit\nthree\n");
      const discovered = await repo.runSd(["opened"]);
      assert.equal(discovered.status, 0, discovered.stderr || discovered.stdout);

      const historyBefore = readUndoHistory(repoWorkspaceDir(repo.cwd));
      const pendingBefore = readPendingRaw(repo);
      const snapshotsBefore = snapshotDirs(repo);

      for (const invocation of READ_ONLY_INVOCATIONS) {
        const result = await repo.runSd(invocation.args);
        assert.equal(result.status, 0, `${invocation.name}: ${result.stderr || result.stdout}`);

        const undoMeta = undoMetaForCommand(repo, invocation.name);
        assert.ok(undoMeta, `${invocation.name} recorded no journal begin record`);
        assert.equal(undoMeta.eligible, false, `${invocation.name} still runs undo capture`);
        assert.equal(
          undoMeta.reason,
          `${invocation.name} is a non-undoable read-only command`,
          `${invocation.name} carries the wrong capture-skip reason`,
        );
      }

      const historyAfter = readUndoHistory(repoWorkspaceDir(repo.cwd));
      assert.deepEqual(
        historyAfter.undo.map((op) => op.eventId),
        historyBefore.undo.map((op) => op.eventId),
        "read-only commands changed the undo stack",
      );
      assert.equal(readPendingRaw(repo), pendingBefore, "read-only commands rewrote pending state");
      assert.deepEqual(snapshotDirs(repo), snapshotsBefore, "read-only commands changed the retained snapshot set");
    } finally {
      repo.destroy();
    }
  });

  it("chunks reports a raw worktree edit through the read-only auto-discovery overlay", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\nthree\n", "base"]] });
    try {
      repo.writeFile("a.txt", "one\nCHANGED\nthree\n");
      const result = await repo.runSd(["chunks", "a.txt"]);
      assert.equal(result.status, 0, result.stderr || result.stdout);
      const envelope = /* SAFETY: asserted as { data: unknown[] }. */ JSON.parse(result.stdout) as { data: unknown[] };
      assert.ok(envelope.data.length > 0, "chunks reported no chunk for an auto-discoverable worktree edit");
    } finally {
      repo.destroy();
    }
  });

  it("a mutating command whose state does not move writes only the before snapshot", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "one\n", "base"]] });
    const real: HostFs = getHostFs();
    const created: string[] = [];
    const snapshotSegment = path.join("undo", "snapshots");
    const counting = /* SAFETY: asserted as HostFs. */ new Proxy(/* SAFETY: asserted as HostFs. */ {} as HostFs, {
      get(_target, prop) {
        if (prop === "mkdirSync") {
          return (target: Parameters<HostFs["mkdirSync"]>[0], options?: Parameters<HostFs["mkdirSync"]>[1]) => {
            const asString = String(target);
            if (asString.includes(snapshotSegment) && /-(before|after)$/.test(asString)) {
              created.push(path.basename(asString));
            }
            return real.mkdirSync(target, options);
          };
        }
        const value = real[/* SAFETY: asserted as keyof HostFs. */ prop as keyof HostFs];
        return isRuntimeFunction(value) ? Function.prototype.bind.call(value, real) : value;
      },
    }) as HostFs;

    // `stream` with no argument exits through the no-op inspection gate;
    // `shelf list` exits through the semantic-fingerprint gate. Both must reach
    // their exit before an after image is written.
    const noChangeInvocations = [["stream"], ["shelf", "list"]];
    try {
      setHostFs(counting);
      for (const args of noChangeInvocations) {
        created.length = 0;
        const result = await repo.runSd(args);
        assert.equal(result.status, 0, result.stderr || result.stdout);
        assert.equal(created.length, 1, `${args.join(" ")}: expected one snapshot directory, got ${created.join(", ")}`);
        assert.ok(created[0].endsWith("-before"), `${args.join(" ")}: expected the sole snapshot to be the before image, got ${created[0]}`);
      }
    } finally {
      setHostFs(real);
      repo.destroy();
    }
  });

  it("an unchanged rewind-style capture writes only the before snapshot", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "one\n", "base"]] });
    const real: HostFs = getHostFs();
    const created: string[] = [];
    const snapshotSegment = path.join("undo", "snapshots");
    const counting = /* SAFETY: asserted as HostFs. */ new Proxy(/* SAFETY: asserted as HostFs. */ {} as HostFs, {
      get(_target, prop) {
        if (prop === "mkdirSync") {
          return (target: Parameters<HostFs["mkdirSync"]>[0], options?: Parameters<HostFs["mkdirSync"]>[1]) => {
            const asString = String(target);
            if (asString.includes(snapshotSegment) && /-(before|after)$/.test(asString)) {
              created.push(path.basename(asString));
            }
            return real.mkdirSync(target, options);
          };
        }
        const value = real[/* SAFETY: asserted as keyof HostFs. */ prop as keyof HostFs];
        return isRuntimeFunction(value) ? Function.prototype.bind.call(value, real) : value;
      },
    }) as HostFs;

    try {
      await repo.open("edit", ["a.txt"], { content: "opened\n" });
      const ctx = {
        repoRoot: repo.cwd,
        workspaceDir: repoWorkspaceDir(repo.cwd),
        wtName: "main",
        homeDir: repo.home,
      };
      const eventId = "rewind-probe-event";

      setHostFs(counting);
      // Recorded extra worktree paths bypass the semantic-fingerprint gate, so
      // this exercises the byte-level state-hash gate on its own.
      const handle = beginUndoCapture(ctx, "rewind", ["rewind"], eventId);
      assert.equal(handle.eligible, true, handle.reason);
      const outcome = finishUndoCapture(ctx, eventId, "rewind", ["rewind"], "main", "ok", handle, ["a.txt"]);

      assert.equal(outcome.eligible, false);
      assert.equal(outcome.reason, "no undo record because state did not change");
      assert.equal(created.length, 1, `expected one snapshot directory, got ${created.join(", ")}`);
      assert.ok(created[0].endsWith("-before"), `expected the sole snapshot to be the before image, got ${created[0]}`);
    } finally {
      setHostFs(real);
      repo.destroy();
    }
  });

  it("the read-only auto-discovery overlay rebases an explicit entry in memory without writing pending state", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "base"]] });
    try {
      const created = await repo.runSd(["change", "explicit-cl"]);
      assert.equal(created.status, 0, created.stderr || created.stdout);
      await repo.open("edit", ["a.txt"], { cl: "explicit-cl", content: "one\nedited\n" });
      const workspaceDir = repoWorkspaceDir(repo.cwd);
      const statePath = pendingPath(workspaceDir, "main");
      const state = /* SAFETY: asserted as { changelists: Record<string, { files: Array<{ workspacePath: string; auto?: boolean }> }>; }. */ JSON.parse(fs.readFileSync(statePath, "utf8")) as {
        changelists: Record<string, { files: Array<{ workspacePath: string; auto?: boolean }> }>;
      };
      const opened = Object.values(state.changelists).flatMap((cl) => cl.files).find((file) => !file.auto);
      assert.ok(opened, "expected an explicitly opened file in the fixture");
      // A stored path that no longer matches the discovered one is what makes
      // the overlay want to rebase and persist.
      const realWorkspacePath = opened.workspacePath;
      opened.workspacePath = path.join(repo.cwd, "stale-a.txt");
      fs.writeFileSync(statePath, JSON.stringify(state, null, 2), "utf8");
      const pendingOnDisk = fs.readFileSync(statePath, "utf8");

      const preview = previewAutoDiscoveredPending(
        JSON.parse(pendingOnDisk),
        repo.cwd,
        undefined,
        undefined,
        { persistExplicitRebase: false },
      );

      const rebased = Object.values(preview.pending.changelists).flatMap((cl) => cl.files).find((file) => !file.auto);
      assert.ok(rebased, "expected the explicit entry to survive into the preview");
      assert.equal(rebased.workspacePath, realWorkspacePath, "the overlay did not rebase the explicit entry in memory");
      assert.equal(fs.readFileSync(statePath, "utf8"), pendingOnDisk, "the overlay wrote pending state it was asked only to preview");
    } finally {
      repo.destroy();
    }
  });
});


