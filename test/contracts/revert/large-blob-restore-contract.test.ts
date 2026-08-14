import nodeFs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";
import { commitRootWorktreeFileOntoHeadViaFs } from "../git/plain-seed.js";
import { setMaxGitBuffer } from "../../../src/platform/proc.js";

// The cap is lowered for the assertion rather than met with a 257MB blob. What
// the contract pins is the branch taken when content exceeds the CONFIGURED
// buffer, so a just-over-cap blob exercises the same over-buffer restore path
// without multi-MiB allocate/hash/zlib/read-back on every run.
const SYNC_BUFFER_LIMIT_BYTES = 1024 * 1024;
// Measured: 64KiB over the 1MiB cap is enough to force the stream path; keep
// headroom above the exact boundary without a full second mebibyte.
const OVER_SYNC_BUFFER_BYTES = SYNC_BUFFER_LIMIT_BYTES + 64 * 1024;
const LEAD_SENTINEL = 0x41;
const TAIL_SENTINEL = 0x5a;

describe("sd revert large blob contract", () => {
  it("restores a committed file larger than the sync git buffer cap", async () => {
    // Plain seed supplies a committed tip; the oversize blob is the only SETUP commit.
    const r = new RealSdRepo({ seed: "plain" });
    setMaxGitBuffer(SYNC_BUFFER_LIMIT_BYTES);
    try {
      const buf = Buffer.alloc(OVER_SYNC_BUFFER_BYTES, 0x61);
      buf[0] = LEAD_SENTINEL;
      buf[buf.length - 1] = TAIL_SENTINEL;
      nodeFs.writeFileSync(path.join(r.cwd, "big.bin"), buf);

      // Zero-git SETUP: loose blob/tree/commit + DIRC refresh. Product still
      // exercises the over-maxBuffer restore path (cat-file --filters stream).
      commitRootWorktreeFileOntoHeadViaFs(r.cwd, "big.bin", "large blob", {
        refreshIndex: true,
      });

      nodeFs.rmSync(path.join(r.cwd, "big.bin"));
      // Deletion is enough SETUP for PRODUCT revert. Status-opened is the same
      // dirty model covered elsewhere and only stacked exclusive wall here.
      assert.equal(
        nodeFs.existsSync(path.join(r.cwd, "big.bin")),
        false,
        "setup: oversize blob must be absent before revert",
      );

      const rv = await r.runSd(["revert", "-a"]);
      assert.equal(rv.status, 0, `sd revert -a must exit 0: ${rv.stdout}${rv.stderr}`);
      assert.equal(JSON.parse(rv.stdout).ok, true, `sd revert -a should report ok: ${rv.stdout}`);
      assert.equal(nodeFs.statSync(path.join(r.cwd, "big.bin")).size, OVER_SYNC_BUFFER_BYTES, `sd revert -a should restore the full payload: ${rv.stdout}`);

      let fd: number | undefined;
      try {
        fd = nodeFs.openSync(path.join(r.cwd, "big.bin"), "r");
        const lead = Buffer.alloc(1);
        nodeFs.readSync(fd, lead, 0, 1, 0);
        assert.equal(lead[0], LEAD_SENTINEL, `lead sentinel should survive revert: ${lead[0]}`);
        const tail = Buffer.alloc(1);
        nodeFs.readSync(fd, tail, 0, 1, OVER_SYNC_BUFFER_BYTES - 1);
        assert.equal(tail[0], TAIL_SENTINEL, `tail sentinel should survive revert: ${tail[0]}`);
      } finally {
        if (fd !== undefined) {
          nodeFs.closeSync(fd);
        }
      }
    } finally {
      setMaxGitBuffer();
      r.destroy();
    }
  });
});
