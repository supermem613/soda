import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { commandSpecs } from "../../src/registry.js";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
const docsFiles = [
  "docs/AGENTIC.md",
  "docs/JOURNAL.md",
  "docs/CONFLICTS.md",
  "docs/CONFIG.md",
  "docs/DIFF.md",
  "docs/GIT-COVERAGE.md",
  "docs/MULTI-AGENT.md",
  "docs/OUTPUT.md",
  "docs/PACK-FORMAT.md",
  "docs/PRINCIPLES.md",
  "docs/SCENARIOS.md",
  "docs/SIDEQUEST.md",
  "docs/STREAMS.md",
];

const stalePatterns = [
  { pattern: /future operation history/i, reason: "stale undo/redo future-work wording" },
  { pattern: /no current .*undo/i, reason: "stale no-current-undo wording" },
  { pattern: /current .*sd undo surface/i, reason: "stale no-current-undo wording" },
];

function readDoc(relativePath: string): string {
  return readFileSync(path.join(repoRoot, relativePath), "utf8");
}

function commandSpec(command: string) {
  const spec = commandSpecs.find((candidate) => candidate.path.join(" ") === command);
  assert.ok(spec, command);
  return spec;
}

describe("docs principles", () => {
  it("rejects stale undo/redo/recovery wording in markdown docs", () => {
    const hits: Array<{ file: string; reason: string; match: string }> = [];

    for (const relativePath of docsFiles) {
      const content = readDoc(relativePath);
      for (const stale of stalePatterns) {
        const match = content.match(stale.pattern);
        if (match) {
          hits.push({ file: relativePath, reason: stale.reason, match: match[0] });
        }
      }
    }

    assert.deepEqual(hits, [], `stale docs wording found: ${hits.map((hit) => `${hit.file}: ${hit.reason} (${hit.match})`).join("; ")}`);
  });

  it("documents the bare-directory rejection for opened-file selectors", () => {
    for (const command of ["assign", "chunks", "diff", "revert"]) {
      const summaries = (commandSpec(command).arguments ?? []).map((argument) => argument.summary).join("\n");
      assert.match(summaries, /dir\/\.\.\./, `${command} should mention dir/...`);
      assert.match(summaries, /bare directory/i, `${command} should mention bare directories`);
    }

    assert.match(readDoc("docs/DIFF.md"), /bare directory/i);
    assert.match(readDoc("docs/AGENTIC.md"), /bare directory/i);
  });

  it("keeps the current recovery principle in the core docs", () => {
    const principles = readDoc("docs/PRINCIPLES.md");
    const journal = readDoc("docs/JOURNAL.md");
    const diff = readDoc("docs/DIFF.md");

    assert.match(principles, /journal evidence/i, "docs/PRINCIPLES.md should describe the journal as evidence plus explicit state");
    assert.match(principles, /current local snapshot recovery/i, "docs/PRINCIPLES.md should describe undo/redo as current local snapshot recovery");
    assert.match(journal, /forensic evidence/i, "docs/JOURNAL.md should describe the journal as forensic evidence");
    assert.match(diff, /local snapshot recovery/i, "docs/DIFF.md should describe current undo/redo recovery as local snapshot recovery");
  });
});
