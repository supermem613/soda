// Extra readHeadDirect tests covering packed refs and missing refs.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { readHeadDirect, resolveGitDir, resolveRefDirect } from "../../src/git/head.js";

describe("git/head / packed ref via readHeadDirect", () => {
  it("readHeadDirect follows HEAD -> ref -> packed-refs", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-head-packed-"));
    try {
      fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
      fs.writeFileSync(path.join(dir, ".git", "HEAD"), "ref: refs/heads/main\n");
      // Loose ref absent. Provide packed-refs.
      fs.writeFileSync(
        path.join(dir, ".git", "packed-refs"),
        "# pack-refs with: peeled fully-peeled sorted\n" +
          "feedfacedeadbeefcafebabe00000000abcdef01 refs/heads/main\n",
      );
      const h = readHeadDirect(dir);
      assert.equal(h.ref, "refs/heads/main");
      assert.equal(h.sha, "feedfacedeadbeefcafebabe00000000abcdef01");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("git/head / missing ref", () => {
  it("HEAD pointing at a ref with no loose file and no packed entry returns sha=null", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-head-missing-"));
    try {
      fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
      fs.writeFileSync(path.join(dir, ".git", "HEAD"), "ref: refs/heads/vanish\n");
      const h = readHeadDirect(dir);
      assert.equal(h.ref, "refs/heads/vanish");
      assert.equal(h.sha, null, `expected null for missing ref, got ${h.sha}`);
      // Sanity-check the inner helper too.
      const sha = resolveRefDirect(resolveGitDir(dir), "refs/heads/vanish");
      assert.equal(sha, null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
