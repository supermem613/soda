import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

describe("pack facets survive a round trip under autocrlf", () => {
  it("round-trips a chunk-scoped pack and a whole-file pack byte-exactly", async () => {
    const author = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    const recipient = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    const chunkPack = path.join(author.cwd, "cl-a.dpk");
    const wholePack = path.join(author.cwd, "whole.dpk");
    try {
      const remoteAuthor = author.runGit(["remote", "add", "origin", "https://example.invalid/repo.git"]);
      assert.equal(remoteAuthor.status, 0, `setup: git remote add author: ${remoteAuthor.stderr || remoteAuthor.stdout}`);
      const remoteRecipient = recipient.runGit(["remote", "add", "origin", "https://example.invalid/repo.git"]);
      assert.equal(remoteRecipient.status, 0, `setup: git remote add recipient: ${remoteRecipient.stderr || remoteRecipient.stdout}`);

      const commit = (repo: TestRepo, rel: string, content: string, msg: string): void => {
        fs.writeFileSync(repo.abs(rel), content);
        const add = repo.runGit(["add", rel]);
        assert.equal(add.status, 0, `setup: git add ${rel}: ${add.stderr || add.stdout}`);
        const commitResult = repo.runGit(["commit", "-qm", msg]);
        assert.equal(commitResult.status, 0, `setup: git commit ${rel}: ${commitResult.stderr || commitResult.stdout}`);
      };

      const chunkSeed = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n";
      const wholeSeed = "1\r\n2\r\n3\r\n";
      commit(author, "f.txt", chunkSeed, "seed");
      commit(author, "g.txt", wholeSeed, "seed whole");
      commit(recipient, "f.txt", chunkSeed, "seed");
      commit(recipient, "g.txt", wholeSeed, "seed whole");

      assert.equal(
        fs.readFileSync(author.abs("f.txt")).toString("utf8"),
        chunkSeed,
        "setup: the author fixture must carry the seeded chunk bytes",
      );
      assert.equal(
        fs.readFileSync(recipient.abs("f.txt")).toString("utf8"),
        chunkSeed,
        "setup: the recipient fixture must carry the seeded chunk bytes",
      );

      fs.writeFileSync(author.abs("f.txt"), "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n");
      const change = await author.runSd(["change", "cl-a"]);
      assert.equal(change.status, 0, `setup: sd change cl-a: ${change.stderr || change.stdout}`);
      const chunk = await author.runSd(["chunk", "-c", "cl-a", "f.txt:2-2"]);
      assert.equal(chunk.status, 0, `setup: sd chunk -c cl-a f.txt:2-2: ${chunk.stderr || chunk.stdout}`);

      const packed = await author.runSd(["pack", "cl-a", "-o", chunkPack]);
      assert.equal(packed.status, 0, `setup: sd pack cl-a: ${packed.stderr || packed.stdout}`);
      assert.ok(fs.existsSync(chunkPack), "setup: the archive must exist after packing");

      const applied = await recipient.runSd(["apply", chunkPack]);
      assert.equal(
        applied.status,
        0,
        `apply must accept an archive whose orig facet matches the recipient's HEAD: ${applied.stderr || applied.stdout}`,
      );

      assert.equal(
        fs.readFileSync(recipient.abs("f.txt")).toString("utf8"),
        "1\r\nB\r\n3\r\n4\r\n5\r\n6\r\n7\r\n",
        "applying the archive must land only cl-a's line-2 chunk, in the recipient's CRLF checkout form",
      );

      fs.writeFileSync(author.abs("g.txt"), "1\r\nEDITED\r\n3\r\n");
      const wholeChange = await author.runSd(["change", "whole"]);
      assert.equal(wholeChange.status, 0, `setup: sd change whole: ${wholeChange.stderr || wholeChange.stdout}`);
      const wholeAssign = await author.runSd(["assign", "-c", "whole", "g.txt"]);
      assert.equal(wholeAssign.status, 0, `setup: sd assign g.txt: ${wholeAssign.stderr || wholeAssign.stdout}`);

      const wholePacked = await author.runSd(["pack", "whole", "-o", wholePack]);
      assert.equal(wholePacked.status, 0, `setup: sd pack whole: ${wholePacked.stderr || wholePacked.stdout}`);

      const wholeApplied = await recipient.runSd(["apply", wholePack]);
      assert.equal(wholeApplied.status, 0, `apply must accept the archive: ${wholeApplied.stderr || wholeApplied.stdout}`);

      assert.equal(
        fs.readFileSync(recipient.abs("g.txt")).toString("utf8"),
        "1\r\nEDITED\r\n3\r\n",
        "a whole-file edit must arrive byte-exactly, in the recipient's CRLF checkout form",
      );
    } finally {
      author.destroy();
      recipient.destroy();
    }
  });
});
