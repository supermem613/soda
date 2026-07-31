import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

describe("real-git clean/smudge boundary for carry", () => {
  it("stores LF blobs and smudges them to CRLF checkout form", () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      const worktreeBytes = "1\r\n2\r\n3\r\n4\r\n5\r\n";
      const storedBytes = "1\n2\n3\n4\n5\n";

      r.writeFile("carry.txt", worktreeBytes);
      r.git(["add", "carry.txt"]);
      r.git(["commit", "-qm", "seed carry"]);

      const blobOid = r.git(["rev-parse", "HEAD:carry.txt"]).stdout.trim();
      const storedBlob = r.git(["cat-file", "-p", blobOid]).stdout;
      assert.equal(storedBlob, storedBytes, "committed blob should be LF-normalized");

      const smudged = r.git(["cat-file", "--filters", "--path=carry.txt", blobOid]).stdout;
      assert.equal(smudged, worktreeBytes, "smudged checkout form should remain CRLF");

      const hashed = r.git(["hash-object", "--path=carry.txt", "--stdin"], {
        input: Buffer.from(worktreeBytes, "utf8"),
      }).stdout.trim();
      assert.equal(hashed, blobOid, "hash-object should match the stored LF blob OID");
    } finally {
      r.destroy();
    }
  });
});
