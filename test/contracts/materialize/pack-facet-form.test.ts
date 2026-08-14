import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract for one whole-file pack facet. Pack production is a checked-in
// fixture (test/fixtures/pack-facet-form/whole.dpk). This card pins the remaining
// git-boundary assertion on the production PAL: apply under core.autocrlf=true
// must land the recipient's CRLF checkout form.

function fixturePackPath(): string {
  const here = path.dirname(fileURLToPath(import.meta.url));
  // Source: test/contracts/materialize -> ../../../test/fixtures/...
  // Precompiled: test-results/compiled/test/contracts/materialize -> same relative climb to repo root via process.cwd.
  const fromCwd = path.join(process.cwd(), "test", "fixtures", "pack-facet-form", "whole.dpk");
  if (nodeFs.existsSync(fromCwd)) {
    return fromCwd;
  }
  return path.resolve(here, "../../../test/fixtures/pack-facet-form/whole.dpk");
}

describe("pack facets survive a round trip under autocrlf", () => {
  it("delivers a whole-file pack in the recipient's CRLF checkout form", async () => {
    const packPath = fixturePackPath();
    assert.ok(nodeFs.existsSync(packPath), `fixture pack missing: ${packPath}`);
    // Zero-git SETUP: shared f.txt tip already under autocrlf with CRLF worktree.
    const recipient = new RealSdRepo({ seed: "ftxt-autocrlf" });
    try {
      const applied = await recipient.runSd(["apply", packPath]);
      assert.equal(applied.status, 0, `apply must accept the archive: ${applied.stderr || applied.stdout}`);

      assert.equal(
        recipient.readBytes("f.txt").toString("utf8"),
        "1\r\nEDITED\r\n3\r\n",
        "a whole-file pack must land byte-exactly in the recipient's CRLF checkout form",
      );
    } finally {
      recipient.destroy();
    }
  });
});
