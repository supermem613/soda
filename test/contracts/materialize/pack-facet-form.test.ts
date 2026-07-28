import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract for pack facets. A .dpk carries an `orig` facet and a
// `changed` facet per file. apply compares orig against the recipient's HEAD to
// detect a base-revision mismatch, and writes changed through the filtered write
// helper, so both facets are stored in git's clean/blob form.
//
// For a file whose chunks are split across changelists the changed facet is not
// the worktree file: it is rebuilt as HEAD plus only that changelist's chunks.
// The chunk ranges being rebuilt are recorded against the checkout form, so the
// rebuild has to run in checkout form and be cleaned back to blob form for the
// archive. Rebuilding against a raw blob pre-image mis-segments the file under
// core.autocrlf and packs content the author never selected.

describe("pack facets survive a round trip under autocrlf", () => {
  it("packs only the named changelist's chunk and applies it back byte-exactly", async () => {
    const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-pack-form-")));
    const packPath = path.join(scratchRoot, "cl-a.dpk");
    const author = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    const recipient = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      const seed = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n";
      author.commit("f.txt", seed, "seed");
      recipient.commit("f.txt", seed, "seed");

      // Two separated edits; only the first belongs to cl-a.
      author.writeFile("f.txt", "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n");
      const change = await author.runSd(["change", "cl-a"]);
      assert.equal(change.status, 0, `setup: sd change cl-a: ${change.stderr || change.stdout}`);
      const chunk = await author.runSd(["chunk", "-c", "cl-a", "f.txt:2-2"]);
      assert.equal(chunk.status, 0, `setup: sd chunk -c cl-a f.txt:2-2: ${chunk.stderr || chunk.stdout}`);

      const packed = await author.runSd(["pack", "cl-a", "-o", packPath]);
      assert.equal(packed.status, 0, `setup: sd pack cl-a: ${packed.stderr || packed.stdout}`);
      assert.ok(nodeFs.existsSync(packPath), "setup: the archive must exist after packing");

      const applied = await recipient.runSd(["apply", packPath]);
      assert.equal(
        applied.status,
        0,
        `apply must accept an archive whose orig facet matches the recipient's HEAD: ${applied.stderr || applied.stdout}`,
      );

      assert.equal(
        recipient.readBytes("f.txt").toString("utf8"),
        "1\r\nB\r\n3\r\n4\r\n5\r\n6\r\n7\r\n",
        "applying the archive must land only cl-a's line-2 chunk, in the recipient's CRLF checkout form",
      );
    } finally {
      author.destroy();
      recipient.destroy();
      nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    }
  });

  it("round-trips a whole-file edit that carries no chunk ownership", async () => {
    const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-pack-whole-")));
    const packPath = path.join(scratchRoot, "whole.dpk");
    const author = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    const recipient = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      const seed = "1\r\n2\r\n3\r\n";
      author.commit("f.txt", seed, "seed");
      recipient.commit("f.txt", seed, "seed");

      // No chunk assignment, so the changed facet takes the whole-file path
      // rather than the rebuilt one.
      author.writeFile("f.txt", "1\r\nEDITED\r\n3\r\n");
      const change = await author.runSd(["change", "whole"]);
      assert.equal(change.status, 0, `setup: sd change whole: ${change.stderr || change.stdout}`);
      const assign = await author.runSd(["assign", "-c", "whole", "f.txt"]);
      assert.equal(assign.status, 0, `setup: sd assign f.txt: ${assign.stderr || assign.stdout}`);

      const packed = await author.runSd(["pack", "whole", "-o", packPath]);
      assert.equal(packed.status, 0, `setup: sd pack whole: ${packed.stderr || packed.stdout}`);

      const applied = await recipient.runSd(["apply", packPath]);
      assert.equal(applied.status, 0, `apply must accept the archive: ${applied.stderr || applied.stdout}`);

      assert.equal(
        recipient.readBytes("f.txt").toString("utf8"),
        "1\r\nEDITED\r\n3\r\n",
        "a whole-file edit must arrive byte-exactly, in the recipient's CRLF checkout form",
      );
    } finally {
      author.destroy();
      recipient.destroy();
      nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    }
  });
});
