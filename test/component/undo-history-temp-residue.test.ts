import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { fs } from "../../src/platform/hostFs.js";
import { discoverRegisteredTempResidue } from "../../src/workspace/persistentStores.js";

test("discoverRegisteredTempResidue reports history.json atomic-temp orphans", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "undo-history-temp-"));
  const workspaceDir = path.join(root, "workspace");
  const undoDir = path.join(workspaceDir, "journal", "undo");
  const historyPath = path.join(undoDir, "history.json");
  const residuePath = `${historyPath}.tmp.4242.1700000000000`;
  const unrelatedPath = path.join(undoDir, "unrelated.tmp.4242.1700000000000");
  try {
    fs.mkdirSync(undoDir, { recursive: true });
    fs.writeFileSync(historyPath, '{"version":1,"undo":[],"redo":[]}\n', "utf8");
    fs.writeFileSync(residuePath, "partial", "utf8");
    fs.writeFileSync(unrelatedPath, "keep", "utf8");

    const residues = discoverRegisteredTempResidue({ workspaceDir });
    assert.ok(
      residues.some((residue) =>
        residue.path === residuePath && residue.descriptorId === "journal-undo-history-temp"
      ),
      "residue list does not contain the seeded history.json.tmp.<pid>.<ts> (no ephemeral undo-history-temp descriptor registered)",
    );
    assert.equal(fs.readFileSync(historyPath, "utf8"), '{"version":1,"undo":[],"redo":[]}\n');
    assert.equal(fs.readFileSync(unrelatedPath, "utf8"), "keep");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});
