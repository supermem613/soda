// Increment 5 (Shadow must-fix) — a delete/modify conflict in the CHUNK model.
// One side deletes the whole file, so that side is ABSENT, not empty. The file
// derives to a single whole-file chunk whose deleting side is reported as null
// (absent). Resolving that chunk toward the deleting side must DELETE the file,
// never write an empty file; the finalize then carries the deletion. Resolving
// toward the surviving side keeps its content. This is the chunk model honoring
// the same absent-side semantics the whole-file `sd resolve --accept` already has.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface ChunkRecord {
  path?: string;
  chunk?: string;
  currentRef?: string;
  otherRef?: string;
  base?: string | null;
  ours?: string | null;
  theirs?: string | null;
  status?: string;
}

async function chunks(r: TestRepo): Promise<ChunkRecord[]> {
  return (JSON.parse((await r.runSdRaw(["conflicts", "--chunks"])).stdout) as { data: ChunkRecord[] }).data;
}

// Build a feature-a-deletes / feature-b-modifies conflict on conf.txt, merged
// into feature-b (the current stream). Returns the repo with the carried
// delete/modify conflict in place.
async function deleteModifyRepo(): Promise<TestRepo> {
  const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "L1\nMID\nL2\n", "c2"]] });
  await r.runSd(["stream", "feature-a"]);
  await r.open("delete", ["conf.txt"]);
  assert.equal((await r.runSd(["submit", "-d", "a deletes conf"])).status, 0);
  await r.runSd(["stream", "default"]);
  await r.runSd(["stream", "feature-b"]);
  await r.open("edit", ["conf.txt"], { content: "L1\nMID-b\nL2\n" });
  assert.equal((await r.runSd(["submit", "-d", "b edits conf"])).status, 0);
  assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "the merge records the delete/modify");
  return r;
}

describe("#per-chunk delete/modify", () => {
  it("reports the deleting side as absent and resolving toward it DELETES the file", { skip: skipAll }, async () => {
    const r = await deleteModifyRepo();
    try {
      const recs = await chunks(r);
      assert.equal(recs.length, 1, "a delete/modify is one whole-file chunk");
      const c = recs[0];
      assert.equal(c.path, "conf.txt");
      assert.ok(c.chunk, "the whole-file chunk has a content-addressed id");
      assert.equal(c.status, "unresolved");
      // feature-b is current (modified -> ours, present); feature-a is the source
      // that deleted (theirs -> ABSENT, reported null).
      assert.equal(c.currentRef, "feature-b");
      assert.equal(c.otherRef, "feature-a");
      assert.ok(c.ours, "the surviving (modify) side carries content");
      assert.equal(c.theirs, null, "the deleting side is reported absent (null), not empty bytes");

      // Resolve the chunk toward the DELETING side -> the file is removed, never
      // left as an empty file.
      assert.equal(
        (await r.runSdRaw(["resolve", "conf.txt", "--chunk", c.chunk!, "--accept", "feature-a"])).status,
        0,
        "resolving the chunk toward the deleting side succeeds",
      );
      assert.equal(fs.existsSync(path.join(r.cwd, "conf.txt")), false, "the file is deleted, not emptied");
      assert.deepEqual(await chunks(r), [], "no conflicts remain");

      assert.equal((await r.runSdRaw(["submit", "-d", "merge feature-a (delete wins)"])).status, 0, "finalize succeeds");
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
      assert.notEqual(
        r.runGit(["cat-file", "-e", `${newTip}:conf.txt`]).status,
        0,
        "the merge commit deletes conf.txt",
      );
    } finally {
      r.destroy();
    }
  });

  it("resolving the same chunk toward the surviving side keeps its content", { skip: skipAll }, async () => {
    const r = await deleteModifyRepo();
    try {
      const c = (await chunks(r))[0];
      assert.equal(
        (await r.runSdRaw(["resolve", "conf.txt", "--chunk", c.chunk!, "--accept", "feature-b"])).status,
        0,
        "resolving toward the surviving (modify) side succeeds",
      );
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        "L1\nMID-b\nL2\n",
        "the surviving side's content is kept",
      );
      assert.deepEqual(await chunks(r), [], "no conflicts remain");
      assert.equal((await r.runSdRaw(["submit", "-d", "merge feature-a (modify wins)"])).status, 0, "finalize succeeds");
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
      assert.equal(r.runGit(["show", `${newTip}:conf.txt`]).stdout, "L1\nMID-b\nL2\n", "the merge keeps the modified content");
    } finally {
      r.destroy();
    }
  });
});
