import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { hashBlob, buildTree, buildCommit } from "../../src/platform/memgit/objects.js";

function oidFor(type: "blob" | "tree" | "commit", body: Buffer): string {
  const header = Buffer.from(`${type} ${body.length}\0`, "utf8");
  return createHash("sha1").update(Buffer.concat([header, body])).digest("hex");
}

function treeBody(entries: Array<{ mode: string; name: string; oid: string }>): Buffer {
  const parts: Buffer[] = [];
  for (const entry of entries) {
    parts.push(Buffer.from(`${entry.mode} ${entry.name}\0`, "utf8"));
    parts.push(Buffer.from(entry.oid, "hex"));
  }
  return Buffer.concat(parts);
}

describe("memgit object hashing", () => {
  it("hashes blobs deterministically for empty, text, binary, and NUL content", () => {
    const contents = [
      Buffer.from(""),
      Buffer.from("hello\n"),
      Buffer.from("a\0b\nc"),
      Buffer.from([0, 1, 2, 255, 10]),
    ];
    for (const content of contents) {
      assert.equal(hashBlob(content), oidFor("blob", content), `blob mismatch for ${content.toString("latin1")}`);
    }
  });

  it("buildTree encodes entries in git tree order for files", () => {
    const aOid = hashBlob(Buffer.from("a\n"));
    const bOid = hashBlob(Buffer.from("bb\n"));
    const entries = [
      { mode: "100644", name: "b.txt", oid: bOid },
      { mode: "100644", name: "a.txt", oid: aOid },
    ];
    const expectedBody = treeBody([
      { mode: "100644", name: "a.txt", oid: aOid },
      { mode: "100644", name: "b.txt", oid: bOid },
    ]);
    const built = buildTree(entries);
    assert.deepEqual(built.body, expectedBody);
    assert.equal(built.oid, oidFor("tree", expectedBody));
  });

  it("buildTree encodes directories as name+/ entries", () => {
    const fileOid = hashBlob(Buffer.from("x\n"));
    const subTreeOid = buildTree([{ mode: "100644", name: "nested.txt", oid: fileOid }]).oid;
    const entries = [
      { mode: "100644", name: "a", oid: fileOid },
      { mode: "40000", name: "sub", oid: subTreeOid },
    ];
    const expectedBody = treeBody([
      { mode: "100644", name: "a", oid: fileOid },
      { mode: "40000", name: "sub", oid: subTreeOid },
    ]);
    const built = buildTree(entries);
    assert.deepEqual(built.body, expectedBody);
    assert.equal(built.oid, oidFor("tree", expectedBody));
  });

  it("buildTree preserves executable and symlink modes", () => {
    const blob = hashBlob(Buffer.from("#!/bin/sh\n"));
    const link = hashBlob(Buffer.from("target.txt"));
    const entries = [
      { mode: "100755", name: "run.sh", oid: blob },
      { mode: "120000", name: "link", oid: link },
    ];
    const expectedBody = treeBody([
      { mode: "120000", name: "link", oid: link },
      { mode: "100755", name: "run.sh", oid: blob },
    ]);
    const built = buildTree(entries);
    assert.deepEqual(built.body, expectedBody);
    assert.equal(built.oid, oidFor("tree", expectedBody));
  });

  it("buildCommit serializes root and child commits deterministically", () => {
    const tree = buildTree([{ mode: "100644", name: "file.txt", oid: hashBlob(Buffer.from("hello\n")) }]).oid;
    const author = { name: "Tester", email: "t@t", when: 1700000000, tz: "+0000" };
    const committer = { ...author };
    const root = buildCommit({
      tree,
      parents: [],
      author,
      committer,
      message: "first commit\n",
    });
    const expectedRootBody = Buffer.from(
      [
        `tree ${tree}`,
        `author ${author.name} <${author.email}> ${author.when} ${author.tz}`,
        `committer ${committer.name} <${committer.email}> ${committer.when} ${committer.tz}`,
        "",
        "first commit\n",
      ].join("\n"),
      "utf8",
    );
    assert.deepEqual(root.body, expectedRootBody);
    assert.equal(root.oid, oidFor("commit", expectedRootBody));

    const child = buildCommit({
      tree,
      parents: [root.oid],
      author,
      committer,
      message: "second commit\n",
    });
    const expectedChildBody = Buffer.from(
      [
        `tree ${tree}`,
        `parent ${root.oid}`,
        `author ${author.name} <${author.email}> ${author.when} ${author.tz}`,
        `committer ${committer.name} <${committer.email}> ${committer.when} ${committer.tz}`,
        "",
        "second commit\n",
      ].join("\n"),
      "utf8",
    );
    assert.deepEqual(child.body, expectedChildBody);
    assert.equal(child.oid, oidFor("commit", expectedChildBody));
  });
});
