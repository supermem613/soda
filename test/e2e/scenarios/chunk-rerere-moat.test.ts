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
import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function runMemGit(repo: TestRepo, args: string[], context: string): void {
  const result = repo.runGit(args);
  assert.equal(result.status, 0, `${context}\n${result.stderr || result.stdout}`);
}

function initBareRemote(repo: TestRepo, remotePath: string): void {
  runMemGit(repo, ["init", "--bare", remotePath], `init bare remote ${remotePath}`);
}

function addRemote(repo: TestRepo, remoteName: string, remotePath: string): void {
  runMemGit(repo, ["remote", "add", remoteName, remotePath], `add remote ${remoteName} ${remotePath}`);
}

function fetchRemote(repo: TestRepo, remoteName: string, refspec: string): void {
  runMemGit(repo, ["fetch", "-q", remoteName, refspec], `fetch ${remoteName} ${refspec}`);
}

function pushRemote(repo: TestRepo, remoteName: string, refspec: string): void {
  runMemGit(repo, ["push", "-q", remoteName, `HEAD:refs/heads/${refspec}`], `push ${remoteName} ${refspec}`);
}

function checkoutRemoteBranch(repo: TestRepo, branchName: string, startPoint: string): void {
  runMemGit(repo, ["checkout", "-q", startPoint], `checkout ${startPoint}`);
  const tip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
  runMemGit(repo, ["update-ref", `refs/heads/${branchName}`, tip], `create local branch ${branchName}`);
  runMemGit(repo, ["checkout", "-q", branchName], `checkout local branch ${branchName}`);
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
    let up: TestRepo | undefined;
    let up2: TestRepo | undefined;
    try {
      const remote = path.join(tmp, "remote.git");
      initBareRemote(r, remote);
      addRemote(r, "origin", remote);

      // A clone is used to advance origin branches independently of the stream.
      up = new TestRepo();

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

      addRemote(up, "origin", remote);
      fetchRemote(up, "origin", "shared-a");
      runMemGit(up, ["config", "user.email", "u@t"], "set clone user.email");
      runMemGit(up, ["config", "user.name", "u"], "set clone user.name");
      checkoutRemoteBranch(up, "shared-a", "origin/shared-a");
      up.writeFile("conf.txt", conf("X2", "Y2"));
      runMemGit(up, ["add", "conf.txt"], "stage origin-side merge 1 edit");
      runMemGit(up, ["commit", "-qm", "origin a edits X and Y"], "commit origin-side merge 1 edit");
      pushRemote(up, "origin", "shared-a");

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

      up2 = new TestRepo();
      addRemote(up2, "origin", remote);
      fetchRemote(up2, "origin", "shared-b");
      runMemGit(up2, ["config", "user.email", "u@t"], "set clone user.email");
      runMemGit(up2, ["config", "user.name", "u"], "set clone user.name");
      checkoutRemoteBranch(up2, "shared-b", "origin/shared-b");
      up2.writeFile("conf.txt", conf("X2", "Z2"));
      runMemGit(up2, ["add", "conf.txt"], "stage origin-side merge 2 edit");
      runMemGit(up2, ["commit", "-qm", "origin b edits X and Z"], "commit origin-side merge 2 edit");
      pushRemote(up2, "origin", "shared-b");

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
      up?.destroy();
      up2?.destroy();
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
