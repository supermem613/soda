import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import path from "node:path";
import { readUndoHistory } from "../../src/journal/undo.js";
import { parsePendingV3 } from "../../src/workspace/pending.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

describe("automatic legacy pending fallback", () => {
  for (const version of [1, 2]) {
    it(`opens and assigns legacy v${version} work without doctor and keeps undo readable`, async () => {
      const repo = new TestRepo({ seed: [["f.txt", "a\nb\nc\n", "seed"]] });
      try {
        const first = await repo.newCl("first");
        const second = await repo.newCl("second");
        repo.writeFile("f.txt", "a\nB\nc\n");
        const pending = repo.readPending();
        const opened = {
          workspacePath: path.join(repo.cwd, "f.txt"),
          depotPath: "//depot/f.txt",
          action: "edit" as const,
          type: "text",
          haveRev: "head",
          openedAt: "",
        };
        pending.changelists[first].files = [opened];
        pending.changelists[second].files = [opened];
        const legacy: Omit<typeof pending, "version"> & { version: number; chunkOwnership?: unknown } = {
          version, changelists: pending.changelists,
        };
        if (version === 2) {
          legacy.chunkOwnership = { "//depot/f.txt": [{ headStart: 1, headLines: 1, cl: first, sig: "old" }] };
        }
        const raw = JSON.stringify(legacy, null, 2) + "\n";
        repo.writePendingRaw(raw);

        const listed = await repo.runSd(["opened"]);
        assert.equal(listed.status, 0, listed.stdout || listed.stderr);
        assert.deepEqual(JSON.parse(listed.stdout).data.changelists.map(
          (change: { cl: string; files: Array<{ path: string }> }) => ({
            cl: change.cl, files: change.files.map((file) => file.path),
          }),
        ), [{ cl: "default", files: ["f.txt"] }]);
        const chunks = await repo.runSd(["chunks", "f.txt"]);
        assert.equal(chunks.status, 0, chunks.stdout || chunks.stderr);

        repo.writePendingRaw(raw);
        const assigned = await repo.runSd(["chunk", "-c", first, "f.txt:2-2"]);
        assert.equal(assigned.status, 0, assigned.stdout || assigned.stderr);
        const current = parsePendingV3(repo.readPending());
        assert.deepEqual(current.changelists[first].files.map((file) => file.depotPath), ["//depot/f.txt"]);
        const event = readUndoHistory(repoWorkspaceDir(repo.cwd)).undo.at(-1);
        assert.ok(event);
        assert.equal(event.command, "chunk");
        const undone = await repo.runSd(["undo", event.eventId]);
        assert.equal(undone.status, 0, undone.stdout || undone.stderr);
        assert.deepEqual(parsePendingV3(repo.readPending()).changelists.default.files, [opened]);
        assert.equal(repo.readFile("f.txt"), "a\nB\nc\n");
      } finally {
        repo.destroy();
      }
    });
  }
});
