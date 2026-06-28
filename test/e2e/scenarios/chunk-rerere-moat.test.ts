// Increment 7 — per-chunk rerere across separate merges (the moat).
//
// A chunk resolved by `sd resolve --chunk` in one merge is taught to the cache,
// content-addressed by its chunk id. In a LATER, independent merge whose
// WHOLE-file triple differs (a different second chunk), the first chunk's triple
// recurs byte-identically and is auto-resolved at record time, so the user is only
// asked about the genuinely new chunk. This is the per-chunk sibling of whole-file
// rerere: it fires even when the whole-file resolution cache misses.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function gitIn(cwd: string, args: string[]): { status: number; stdout: string; stderr: string } {
  const r = spawnSync("git", args, {
    cwd,
    encoding: "utf8",
    env: {
      ...process.env,
      GIT_CONFIG_GLOBAL: path.join(cwd, ".gitconfig-none"),
      GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
    },
  });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

interface ChunkRecord {
  path?: string;
  chunk?: string;
  ordinal?: number;
  status?: string;
  accepted?: string;
}

async function chunks(r: TestRepo): Promise<ChunkRecord[]> {
  return (JSON.parse((await r.runSdRaw(["conflicts", "--chunks"])).stdout) as { data: ChunkRecord[] }).data;
}

describe("#per-chunk rerere across merges", () => {
  it("auto-resolves a recurring chunk in a later merge whose whole-file triple differs", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-chunk-moat-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);

      // A clone is used to advance origin branches independently of the stream.
      const up = path.join(tmp, "up");

      // The shared chunk "X": base X0, the stream side X1, the origin side X2. It
      // is the SAME in both merges, separated by stable context lines so it forms
      // its own chunk. The SECOND chunk differs between the two merges (Y then Z),
      // so the whole-file triple — and thus the whole-file rerere key — differs.
      const conf = (a: string, b: string) => `top\n${a}\nmid\n${b}\nbot\n`;

      // ---- Merge 1: stream feature-a vs origin/shared-a, chunks X and Y ----
      // Seed conf.txt at the common base for merge 1 and publish it.
      await r.open("add", ["conf.txt"], { content: conf("X0", "Y0") });
      assert.equal((await r.runSd(["submit", "-d", "seed conf for merge 1"])).status, 0);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      await r.runSd(["stream", "feature-a"]);
      assert.equal((await r.runSd(["push", "shared-a"])).status, 0);
      await r.open("edit", ["conf.txt"], { content: conf("X1", "Y1") });
      assert.equal((await r.runSd(["submit", "-d", "stream a edits X and Y"])).status, 0);

      assert.equal(gitIn(tmp, ["clone", "-q", remote, up]).status, 0);
      gitIn(up, ["config", "user.email", "u@t"]);
      gitIn(up, ["config", "user.name", "u"]);
      assert.equal(gitIn(up, ["checkout", "-q", "-b", "shared-a", "origin/shared-a"]).status, 0);
      fs.writeFileSync(path.join(up, "conf.txt"), conf("X2", "Y2"));
      gitIn(up, ["add", "conf.txt"]);
      gitIn(up, ["commit", "-qm", "origin a edits X and Y"]);
      assert.equal(gitIn(up, ["push", "-q", "origin", "shared-a"]).status, 0);

      assert.equal((await r.runSdRaw(["pull"])).status, 0, "merge 1 records the two-chunk conflict");
      let recs = await chunks(r);
      assert.equal(recs.length, 2, "merge 1 has two conflict chunks (X and Y)");
      const m1 = [...recs].sort((a, b) => (a.ordinal ?? 0) - (b.ordinal ?? 0));
      const xChunkId = m1[0].chunk!;

      // Resolve BOTH chunks per-chunk, teaching each to the chunk cache. X is taken
      // toward the stream (feature-a); Y toward origin.
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "--chunk", m1[0].chunk!, "--accept", "feature-a"])).status, 0);
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "--chunk", m1[1].chunk!, "--accept", "origin/shared-a"])).status, 0);
      assert.deepEqual(await chunks(r), [], "merge 1 fully resolved");
      assert.equal((await r.runSdRaw(["submit", "-d", "finalize merge 1"])).status, 0, "merge 1 finalizes");

      // ---- Merge 2: stream feature-b vs origin/shared-b, chunks X (SAME) and Z ----
      await r.runSd(["stream", "default"]);
      // Seed conf for merge 2's base: same X0, different second line Z0. Publish.
      await r.open("edit", ["conf.txt"], { content: conf("X0", "Z0") });
      assert.equal((await r.runSd(["submit", "-d", "seed conf for merge 2"])).status, 0);
      assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

      await r.runSd(["stream", "feature-b"]);
      assert.equal((await r.runSd(["push", "shared-b"])).status, 0);
      await r.open("edit", ["conf.txt"], { content: conf("X1", "Z1") });
      assert.equal((await r.runSd(["submit", "-d", "stream b edits X and Z"])).status, 0);

      const up2 = path.join(tmp, "up2");
      assert.equal(gitIn(tmp, ["clone", "-q", remote, up2]).status, 0);
      gitIn(up2, ["config", "user.email", "u@t"]);
      gitIn(up2, ["config", "user.name", "u"]);
      assert.equal(gitIn(up2, ["checkout", "-q", "-b", "shared-b", "origin/shared-b"]).status, 0);
      fs.writeFileSync(path.join(up2, "conf.txt"), conf("X2", "Z2"));
      gitIn(up2, ["add", "conf.txt"]);
      gitIn(up2, ["commit", "-qm", "origin b edits X and Z"]);
      assert.equal(gitIn(up2, ["push", "-q", "origin", "shared-b"]).status, 0);

      // Merge 2's pull: chunk X's triple (X0/X1/X2) is byte-identical to merge 1's,
      // so chunk-rerere auto-resolves it toward feature-a (the cached side). Only Z
      // is left for the user.
      assert.equal((await r.runSdRaw(["pull"])).status, 0, "merge 2 records the conflict");
      recs = await chunks(r);
      assert.equal(recs.length, 2, "merge 2 still derives two chunks (X and Z)");
      const xRec = recs.find((c) => c.chunk === xChunkId);
      assert.ok(xRec, "chunk X recurs with the SAME content-addressed id across merges");
      assert.equal(xRec!.status, "resolved", "chunk X is auto-resolved by the per-chunk rerere cache");
      assert.equal(xRec!.accepted, "ours", "X auto-resolves toward the side cached in merge 1 (the stream)");
      const zRec = recs.find((c) => c.chunk !== xChunkId);
      assert.equal(zRec!.status, "unresolved", "the new chunk Z is still left for the user");

      // The worktree reflects the auto-resolution: X1 present, only Z markered.
      const wt = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.match(wt, /X1/, "chunk X shows the auto-accepted stream side");
      assert.equal((wt.match(/<{7}/g) ?? []).length, 1, "only chunk Z is markered (single-level)");
      assert.match(wt, /Z1\n=+\nZ2/, "chunk Z still carries both sides");
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
