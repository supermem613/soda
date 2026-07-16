import assert from "node:assert/strict";
import { describe, it } from "node:test";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";
import { readManifest, migrateLegacyShelves } from "../../src/workspace/shelfManifest.js";

describe("shelf manifest migration", () => {
  it("migrates a legacy shelf archive into an index manifest", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const cl = await r.newCl("legacycl");
      await r.open("edit", ["a.txt"], { cl, content: "shelved\n" });
      const created = await r.runSd(["shelf", "save", cl]);
      assert.equal(created.status, 0, created.stderr);

      const shelvesDir = path.join(r.workspaceRepoDir(), "shelves");
      const entries = fs.readdirSync(shelvesDir);
      const dpkEntry = entries.find((name) => name.endsWith(".dpk"));
      assert.ok(dpkEntry, "expected a shelf archive to exist");

      const legacyPath = path.join(shelvesDir, dpkEntry);
      const renamedPath = path.join(shelvesDir, "legacy-cl.dpk");
      fs.renameSync(legacyPath, renamedPath);

      const indexPath = path.join(shelvesDir, "index.json");
      if (fs.existsSync(indexPath)) {
        fs.rmSync(indexPath, { force: true });
      }

      migrateLegacyShelves(r.workspaceRepoDir());

      assert.ok(fs.existsSync(indexPath), "expected manifest index.json after migration");
      const manifest = readManifest(r.workspaceRepoDir());
      assert.equal(manifest.formatVersion, 1);
      assert.equal(Object.keys(manifest.shelves).length, 1, "expected exactly one shelf entry after migration");

      const entry = Object.values(manifest.shelves)[0];
      assert.equal(entry.sourceCl, "legacy-cl");
      assert.equal(entry.name, "legacy-cl");
      assert.match(entry.id, /^s-[0-9a-hjkmnp-tv-z]{10}$/);
      assert.ok(fs.existsSync(path.join(shelvesDir, entry.id + ".dpk")));
      assert.equal(fs.existsSync(path.join(shelvesDir, "legacy-cl.dpk")), false, "legacy archive should have been renamed, not duplicated");

      const firstId = entry.id;
      migrateLegacyShelves(r.workspaceRepoDir());
      const manifestAgain = readManifest(r.workspaceRepoDir());
      assert.equal(Object.keys(manifestAgain.shelves).length, 1, "expected idempotent migration to preserve one entry");
      const entryAgain = manifestAgain.shelves[firstId];
      assert.ok(entryAgain, "expected the migrated shelf entry to remain available");
      assert.equal(entryAgain.id, firstId);
      assert.equal(entryAgain.sourceCl, "legacy-cl");
      assert.equal(entryAgain.name, "legacy-cl");
      assert.ok(fs.existsSync(path.join(shelvesDir, firstId + ".dpk")));
      assert.equal(fs.existsSync(path.join(shelvesDir, "legacy-cl.dpk")), false, "idempotent migration should not reintroduce the legacy archive path");
    } finally {
      r.destroy();
    }
  });
});
