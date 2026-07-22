import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { readBlobsAtBatch } from "../../src/git/plumbing.js";
import { testGitBackend } from "../support/testBackend.js";

// A single git cat-file --batch emits the concatenation of every requested blob
// on stdout, and the async git backend materializes that stdout as one Buffer.
// Node caps a single Buffer near 2GiB, so an unbounded batch over a large
// changelist would throw ERR_BUFFER_TOO_LARGE the same way the sync path threw
// ENOBUFS. readBlobsAtBatch must therefore split its reads so no single batch
// exceeds a byte budget, while returning identical content.

function tmpRepo(): string {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-read-blobs-chunk-")));
  testGitBackend.run(["init"], { cwd: repo });
  return repo;
}

function makeTree(repo: string, files: Record<string, string>): string {
  const idx = path.join(repo, `.scratch-${Math.random().toString(36).slice(2)}`);
  const env = { ...process.env, GIT_INDEX_FILE: idx };
  for (const [p, content] of Object.entries(files)) {
    const blob = testGitBackend
      .run(["hash-object", "-w", "--stdin"], { cwd: repo, stdin: Buffer.from(content, "utf8") })
      .stdout.toString("utf8")
      .trim();
    testGitBackend.run(["update-index", "--add", "--cacheinfo", `100644,${blob},${p}`], { cwd: repo, env });
  }
  return testGitBackend.run(["write-tree"], { cwd: repo, env }).stdout.toString("utf8").trim();
}

function countArgv(calls: string[][], prefix: string[]): number {
  return calls.filter((c) => prefix.every((tok, i) => c[i] === tok)).length;
}

describe("readBlobsAtBatch bounds batch stdout by a byte budget", { concurrency: false }, () => {
  it("splits reads into multiple bounded batches when content exceeds the budget", async () => {
    const repo = tmpRepo();
    try {
      const files = {
        "a.txt": "AAAAAAAA",
        "b.txt": "BBBBBBBB",
        "c.txt": "CCCCCCCC",
      };
      const tree = makeTree(repo, files);

      testGitBackend.drainCalls();
      // An 8-byte budget with three 8-byte blobs forces one blob per batch.
      const blobs = await readBlobsAtBatch(tree, ["a.txt", "b.txt", "c.txt"], repo, 8);
      const calls = testGitBackend.drainCalls();

      assert.ok(
        countArgv(calls, ["cat-file", "--batch"]) >= 2,
        `expected the read to fan out into multiple bounded batches, saw calls: ${JSON.stringify(calls)}`,
      );

      assert.equal(blobs.get("a.txt")?.toString("utf8"), "AAAAAAAA");
      assert.equal(blobs.get("b.txt")?.toString("utf8"), "BBBBBBBB");
      assert.equal(blobs.get("c.txt")?.toString("utf8"), "CCCCCCCC");
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });

  it("reads through a single batch when the content fits the budget", async () => {
    const repo = tmpRepo();
    try {
      const tree = makeTree(repo, { "a.txt": "AAAA", "b.txt": "BBBB" });

      testGitBackend.drainCalls();
      const blobs = await readBlobsAtBatch(tree, ["a.txt", "b.txt"], repo);
      const calls = testGitBackend.drainCalls();

      assert.equal(
        countArgv(calls, ["cat-file", "--batch"]),
        1,
        `a read within budget should stay a single batch, saw calls: ${JSON.stringify(calls)}`,
      );
      assert.equal(blobs.get("a.txt")?.toString("utf8"), "AAAA");
      assert.equal(blobs.get("b.txt")?.toString("utf8"), "BBBB");
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });
});
