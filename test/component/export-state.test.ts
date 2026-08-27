import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { TestRepo } from "./harness.js";

function dataOf<T>(stdout: string): T {
  return /* SAFETY: asserted as T. */ JSON.parse(stdout).data as T;
}

describe("sd export-state / import-state", () => {
  it("restores pending changelist state from a state archive", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const archive = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "soda-state-")), "state.zip");
    try {
      const opened = await repo.open("edit", ["README.md"], { content: "edited\n" });
      assert.equal(opened.status, 0, opened.stderr || opened.stdout);

      const exported = await repo.runSd(["recovery", "export", "-o", archive]);
      assert.equal(exported.status, 0, exported.stderr || exported.stdout);
      const exportData = /* SAFETY: asserted as { file: string; workspaceFiles: number }. */ dataOf(exported.stdout) as { file: string; workspaceFiles: number };
      assert.equal(exportData.file, archive);
      assert.ok(exportData.workspaceFiles > 0);

      const reverted = await repo.runSd(["revert", "-a"]);
      assert.equal(reverted.status, 0, reverted.stderr || reverted.stdout);
      const empty = await repo.runSd(["opened"]);
      assert.equal(JSON.parse(empty.stdout).data.changelists.length, 0);

      const imported = await repo.runSd(["recovery", "import", "-i", archive]);
      assert.equal(imported.status, 0, imported.stderr || imported.stdout);

      const after = await repo.runSd(["opened"]);
      const changelists = /* SAFETY: asserted as Array<{ files: Array<{ path: string; action: string }> }>. */ JSON.parse(after.stdout).data.changelists as Array<{ files: Array<{ path: string; action: string }> }>;
      assert.equal(changelists.length, 1);
      assert.equal(changelists[0].files[0].path, "README.md");
      assert.equal(changelists[0].files[0].action, "edit");
    } finally {
      repo.destroy();
    }
  });
});
