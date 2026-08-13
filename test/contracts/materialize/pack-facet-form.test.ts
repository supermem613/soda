import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract for one whole-file pack facet. The chunk-scoped lifecycle
// now lives in the component test; this card pins the git-boundary assertion
// that remains on the production PAL: a packed facet must reach a recipient
// under core.autocrlf=true and land in the recipient's CRLF checkout form.

describe("pack facets survive a round trip under autocrlf", () => {
  it("delivers a whole-file pack in the recipient's CRLF checkout form", async () => {
    const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-pack-form-")));
    const packPath = path.join(scratchRoot, "whole.dpk");
    // Zero-git SETUP: shared f.txt tip already under autocrlf with CRLF worktree.
    const author = new RealSdRepo({ seed: "ftxt-autocrlf" });
    const recipient = new RealSdRepo({ seed: "ftxt-autocrlf" });
    try {
      author.writeFile("f.txt", "1\r\nEDITED\r\n3\r\n");
      const packed = await author.runSd(["pack", "default", "-o", packPath]);
      assert.equal(packed.status, 0, `setup: sd pack default: ${packed.stderr || packed.stdout}`);
      assert.ok(nodeFs.existsSync(packPath), "setup: the archive must exist after packing");

      const applied = await recipient.runSd(["apply", packPath]);
      assert.equal(applied.status, 0, `apply must accept the archive: ${applied.stderr || applied.stdout}`);

      assert.equal(
        recipient.readBytes("f.txt").toString("utf8"),
        "1\r\nEDITED\r\n3\r\n",
        "a whole-file pack must land byte-exactly in the recipient's CRLF checkout form",
      );
    } finally {
      author.destroy();
      recipient.destroy();
      nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    }
  });
});
