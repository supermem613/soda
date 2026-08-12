import { strict as assert } from "node:assert";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { journalDir } from "../../../src/journal/paths.js";
import { undoHistoryPath } from "../../../src/journal/undo.js";
import { fs } from "../../../src/platform/hostFs.js";
import { installMemFs } from "../../support/memfs.js";

installMemFs();

function withWorkspaceDir(fn: (workspaceDir: string) => void): void {
  const workspaceDir = fs.mkdtempSync(path.join(tmpdir(), "soda-journal-paths-"));
  try {
    fn(workspaceDir);
  } finally {
    fs.rmSync(workspaceDir, { recursive: true, force: true });
  }
}

describe("journal paths", () => {
  it("creates and returns the journal dir", () => {
    withWorkspaceDir((workspaceDir) => {
      const journalRoot = path.join(workspaceDir, "journal");

      assert.equal(journalDir(workspaceDir), journalRoot);
      assert.equal(fs.statSync(journalRoot).isDirectory(), true);
      assert.equal(undoHistoryPath(workspaceDir), path.join(journalRoot, "undo", "history.json"));
    });
  });
});
