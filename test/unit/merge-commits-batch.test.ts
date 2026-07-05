import { describe, it, afterEach } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { mergeCommits } from "../../src/merge/mergeCommits.js";
import { MemGitBackend } from "../support/memorypal/backend.js";
import { setGitBackend, type GitBackend, type ProcRunOpts } from "../../src/platform/proc.js";

// The merge engine reads every changed blob across base/ours/theirs. Reading
// them one `cat-file blob <sha>` spawn at a time cost one subprocess per side
// per changed path on the hot reconcile path. This proves the engine now reads
// all needed blobs through a single batched `cat-file --batch` while producing
// the identical merged tree, conflicts, and clean writes.

const memBackend = new MemGitBackend();

function recordingBackend(calls: string[][]): GitBackend {
  return new Proxy(memBackend, {
    get(target, prop, receiver) {
      if (prop === "run") {
        return (args: string[], opts: ProcRunOpts) => {
          calls.push(args);
          return target.run(args, opts);
        };
      }
      const value = Reflect.get(target, prop, receiver);
      return typeof value === "function" ? value.bind(target) : value;
    },
  }) as unknown as GitBackend;
}

function tmpRepo(): string {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-merge-batch-")));
  memBackend.run(["init"], { cwd: repo });
  return repo;
}

// Build a tree object directly from path -> content, bypassing the working
// index via a throwaway GIT_INDEX_FILE. Returns the tree sha, which mergeCommits
// accepts anywhere it accepts a commit ref.
function makeTree(repo: string, files: Record<string, string>): string {
  const idx = path.join(repo, `.scratch-${Math.random().toString(36).slice(2)}`);
  const env = { ...process.env, GIT_INDEX_FILE: idx };
  for (const [p, content] of Object.entries(files)) {
    const blob = memBackend
      .run(["hash-object", "-w", "--stdin"], { cwd: repo, stdin: Buffer.from(content, "utf8") })
      .stdout.toString("utf8")
      .trim();
    memBackend.run(["update-index", "--add", "--cacheinfo", `100644,${blob},${p}`], { cwd: repo, env });
  }
  return memBackend.run(["write-tree"], { cwd: repo, env }).stdout.toString("utf8").trim();
}

function countArgv(calls: string[][], prefix: string[]): number {
  return calls.filter((c) => prefix.every((tok, i) => c[i] === tok)).length;
}

afterEach(() => {
  setGitBackend(null);
});

describe("mergeCommits blob reads", { concurrency: false }, () => {
  it("reads every changed blob through a single cat-file --batch and merges correctly", () => {
    const repo = tmpRepo();
    try {
      const base = makeTree(repo, {
        "a.txt": "base-a\n",
        "b.txt": "base-b\n",
        "unchanged.txt": "same\n",
        "clean.txt": "L1\nL2\nL3\nL4\nL5\n",
        "conflict.txt": "X1\nX2\nX3\n",
      });
      const ours = makeTree(repo, {
        "a.txt": "ours-a\n",
        "b.txt": "base-b\n",
        "unchanged.txt": "same\n",
        "clean.txt": "O1\nL2\nL3\nL4\nL5\n",
        "conflict.txt": "OURS\nX2\nX3\n",
      });
      const theirs = makeTree(repo, {
        "a.txt": "base-a\n",
        "b.txt": "theirs-b\n",
        "unchanged.txt": "same\n",
        "clean.txt": "L1\nL2\nL3\nL4\nT5\n",
        "conflict.txt": "THEIRS\nX2\nX3\n",
      });

      const calls: string[][] = [];
      setGitBackend(recordingBackend(calls));

      const scratchIndex = path.join(repo, ".merge-index");
      const result = mergeCommits(repo, { base, ours, theirs }, scratchIndex);

      // The reconcile hot path issues exactly one batched object read for all
      // the blobs the merge needs.
      assert.equal(
        countArgv(calls, ["cat-file", "--batch"]),
        1,
        `expected a single cat-file --batch, saw calls: ${JSON.stringify(calls)}`,
      );

      // Behavior preserved: one true conflict, correct sides.
      assert.equal(result.conflicts.length, 1);
      const conflict = result.conflicts[0];
      assert.equal(conflict.path, "conflict.txt");
      assert.equal(Buffer.from(conflict.base ?? "", "base64").toString("utf8"), "X1\nX2\nX3\n");
      assert.equal(Buffer.from(conflict.ours ?? "", "base64").toString("utf8"), "OURS\nX2\nX3\n");
      assert.equal(Buffer.from(conflict.theirs ?? "", "base64").toString("utf8"), "THEIRS\nX2\nX3\n");

      // Behavior preserved: clean writes for the ours-only, theirs-only, and
      // non-overlapping both-changed paths.
      const writes = new Map(result.cleanWrites.map((w) => [w.path, w.bytes?.toString("utf8") ?? null]));
      assert.equal(writes.get("a.txt"), "ours-a\n");
      assert.equal(writes.get("b.txt"), "theirs-b\n");
      assert.equal(writes.get("clean.txt"), "O1\nL2\nL3\nL4\nT5\n");
      assert.equal(writes.has("unchanged.txt"), false);
      assert.equal(writes.has("conflict.txt"), false);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });
});
