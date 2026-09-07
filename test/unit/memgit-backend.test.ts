import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { MemGitBackend } from "../support/memorypal/backend.js";
import { buildTree, hashObject } from "../../src/git/objects.js";

function tempDir(prefix: string): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

function blobOid(content: string): string {
  return hashObject("blob", Buffer.from(content)).oid;
}

function buildExpectedTree(entries: Array<{ mode: string; oid: string; path: string }>): string {
  const walk = (items: Array<{ mode: string; oid: string; path: string }>): string => {
    const treeEntries: Array<{ mode: string; name: string; oid: string }> = [];
    const buckets = new Map<string, Array<{ mode: string; oid: string; path: string }>>();
    for (const entry of items) {
      const slash = entry.path.indexOf("/");
      if (slash === -1) {
        treeEntries.push({ mode: entry.mode, name: entry.path, oid: entry.oid });
      } else {
        const name = entry.path.slice(0, slash);
        const rest = entry.path.slice(slash + 1);
        const bucket = buckets.get(name) ?? [];
        bucket.push({ ...entry, path: rest });
        buckets.set(name, bucket);
      }
    }
    for (const [name, childEntries] of buckets) {
      treeEntries.push({ mode: "40000", name, oid: walk(childEntries) });
    }
    return buildTree(treeEntries).oid;
  };
  return walk(entries);
}

describe("MemGitBackend porcelain in memory", () => {
  it("init/add/commit produces the same tree, listing, content, branch, and history", () => {
    const cwd = tempDir("memgit-backend-");
    try {
      const be = new MemGitBackend();
      const seed: Array<[string, string, string]> = [
        ["a.txt", "alpha\n", "first"],
        ["dir/b.txt", "bravo\n", "second"],
        ["a.txt", "alpha2\n", "third"],
      ];

      be.run(["init"], { cwd });
      be.run(["config", "--local", "user.name", "tester"], { cwd });
      be.run(["config", "--local", "user.email", "t@t"], { cwd });

      for (const [rel, content, msg] of seed) {
        const abs = path.join(cwd, rel);
        fs.mkdirSync(path.dirname(abs), { recursive: true });
        fs.writeFileSync(abs, content);
        be.run(["add", rel], { cwd });
        be.run(["commit", "-qm", msg], { cwd });
      }

      const expectedEntries = [
        { mode: "100644", oid: blobOid("alpha2\n"), path: "a.txt" },
        { mode: "100644", oid: blobOid("bravo\n"), path: "dir/b.txt" },
      ];
      const expectedTree = buildExpectedTree(expectedEntries);
      const expectedLs = expectedEntries
        .map((entry) => `${entry.mode} blob ${entry.oid}\t${entry.path}`)
        .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
        .join("\n");

      assert.equal(be.run(["rev-parse", "HEAD^{tree}"], { cwd }).stdout.toString().trim(), expectedTree);
      assert.equal(be.run(["ls-tree", "-r", "HEAD"], { cwd }).stdout.toString().trim(), expectedLs);
      assert.equal(be.run(["show", "HEAD:a.txt"], { cwd }).stdout.toString(), "alpha2\n");
      assert.equal(be.run(["symbolic-ref", "--short", "HEAD"], { cwd }).stdout.toString().trim(), "main");
      assert.equal(be.run(["rev-list", "HEAD", "--count"], { cwd }).stdout.toString().trim(), "3");
      assert.equal(
        be
          .run(["log", "--oneline"], { cwd })
          .stdout.toString()
          .trim()
          .split("\n")
          .map((line) => line.split(" ").slice(1).join(" "))
          .join("\n"),
        "third\nsecond\nfirst",
      );
    } finally {
      fs.rmSync(cwd, { recursive: true, force: true });
    }
  });

  it("a deletion staged with add removes the path from the next tree", () => {
    const cwd = tempDir("memgit-backend-delete-");
    try {
      const be = new MemGitBackend();
      be.run(["init"], { cwd });

      fs.writeFileSync(path.join(cwd, "keep.txt"), "k\n");
      fs.writeFileSync(path.join(cwd, "drop.txt"), "d\n");
      be.run(["add", "-A"], { cwd });
      be.run(["commit", "-qm", "both"], { cwd });

      fs.rmSync(path.join(cwd, "drop.txt"));
      be.run(["add", "-A"], { cwd });
      be.run(["commit", "-qm", "drop"], { cwd });

      const expectedEntries = [{ mode: "100644", oid: blobOid("k\n"), path: "keep.txt" }];
      assert.equal(be.run(["rev-parse", "HEAD^{tree}"], { cwd }).stdout.toString().trim(), buildExpectedTree(expectedEntries));
      assert.equal(
        be.run(["ls-tree", "-r", "HEAD"], { cwd }).stdout.toString().trim(),
        `${expectedEntries[0].mode} blob ${expectedEntries[0].oid}\t${expectedEntries[0].path}`,
      );
      assert.equal(be.run(["show", "HEAD:keep.txt"], { cwd }).stdout.toString(), "k\n");
    } finally {
      fs.rmSync(cwd, { recursive: true, force: true });
    }
  });
});