import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { writeShelfArchive, readShelf, shelfPath } from "../../src/workspace/shelves.js";
import { encodeManifest } from "../../src/pack/manifest.js";

describe("shelf archive replacement", () => {
  it("preserves the existing shelf when replacement fails", async () => {
    const workspaceDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-shelves-")));
    const cl = "cl1";
    const manifestText = encodeManifest(
      {
        versionRead: 6,
        port: "p",
        user: "u",
        client: "c",
        datime: 1,
        description: "original",
      },
      [],
    );

    try {
      await writeShelfArchive(workspaceDir, cl, manifestText, []);
      const original = await readShelf(workspaceDir, cl);
      assert.deepEqual(original, { description: "original", files: [], provenance: {} });

      await assert.rejects(async () => {
        await writeShelfArchive(workspaceDir, cl, manifestText, [{ name: "missing.txt", sourcePath: path.join(workspaceDir, "missing-file.txt") }]);
      }, /soda:/);

      assert.equal(fs.existsSync(shelfPath(workspaceDir, cl)), true);
      const afterFailure = await readShelf(workspaceDir, cl);
      assert.deepEqual(afterFailure, original);
    } finally {
      fs.rmSync(workspaceDir, { recursive: true, force: true });
    }
  });
});
