import { strict as assert } from "node:assert";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, it } from "node:test";

import { commandSpecs } from "../../src/registry.js";
import { exemptionWorkflowAllowsCommand, isExemptionWorkflow } from "../../src/journal/undoRedoExemptionWorkflows.js";
import { READ_ONLY_COMMANDS } from "../../src/journal/readOnlyCommands.js";
import { UNDO_REDO_COVERAGE, type UndoRedoCoverageCategory } from "../fixtures/undoRedoCoverage.js";

const registryCommands = commandSpecs.filter((command) => command.path.length === 1).map((command) => command.path[0]);
const validCategories: UndoRedoCoverageCategory[] = ["cycle-covered", "read-preserves-redo", "explicit-exception", "exempt"];
const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");

function sorted(values: Iterable<string>): string[] {
  return [...values].sort();
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function flattenManifest(): Array<{ category: UndoRedoCoverageCategory; command: string }> {
  return (/* SAFETY: asserted as Array<[UndoRedoCoverageCategory, { commands: Array<{ command: string; reason?: string; test?: { file: string; name: string } }> }]>. */ Object.entries(UNDO_REDO_COVERAGE) as Array<[UndoRedoCoverageCategory, { commands: Array<{ command: string; reason?: string; test?: { file: string; name: string } }> }]>).flatMap(([category, group]) =>
    group.commands.map((entry) => ({ category, command: entry.command })),
  );
}

function readReferencedTestFile(filePath: string): string {
  const absolutePath = resolve(repoRoot, filePath);
  assert.ok(existsSync(absolutePath), `Referenced test file does not exist: ${filePath}`);
  return readFileSync(absolutePath, "utf8");
}

function hasExactTestInvocation(content: string, testName: string): boolean {
  const escapedName = escapeRegExp(testName);
  return new RegExp(`(?:it|test)\\s*\\(\\s*["']${escapedName}["']`).test(content);
}

describe("undo/redo coverage manifest", () => {
  it("classifies every top-level registry command exactly once", () => {
    const manifestEntries = flattenManifest();
    const classifiedCommands = new Set(manifestEntries.map((entry) => entry.command));
    const unclassified = sorted(registryCommands.filter((command) => !classifiedCommands.has(command)));
    const phantom = sorted([...classifiedCommands].filter((command) => !registryCommands.includes(command)));

    assert.deepEqual(unclassified, [], `Commands missing from undo/redo manifest: ${unclassified.join(", ")}`);
    assert.deepEqual(phantom, [], `Manifest contains commands that are not in the registry: ${phantom.join(", ")}`);

    const seen = new Map<string, UndoRedoCoverageCategory>();
    for (const entry of manifestEntries) {
      const previousCategory = seen.get(entry.command);
      assert.equal(previousCategory, undefined, `Command '${entry.command}' appears in more than one category (${previousCategory}, ${entry.category})`);
      seen.set(entry.command, entry.category);
    }
  });

  it("uses supported categories and records reasons or tests where required", () => {
    const manifestEntries = flattenManifest();
    const categoryLookup = new Map<string, UndoRedoCoverageCategory>();

    for (const entry of manifestEntries) {
      assert.ok(validCategories.includes(entry.category), `Unsupported category '${entry.category}'`);
      const manifestEntry = Object.values(UNDO_REDO_COVERAGE)
        .flatMap((group) => group.commands)
        .find((candidate) => candidate.command === entry.command);
      assert.ok(manifestEntry, `No manifest entry found for '${entry.command}'`);

      if (entry.category === "explicit-exception") {
        assert.ok(manifestEntry.reason && manifestEntry.reason.trim().length > 0, `Explicit exception '${entry.command}' must include a reason`);
      }

      if (entry.category === "cycle-covered" || entry.category === "read-preserves-redo") {
        assert.ok(manifestEntry.test && manifestEntry.test.file.trim().length > 0 && manifestEntry.test.name.trim().length > 0, `Coverage entry for '${entry.command}' must include a test file/name`);
      }

      categoryLookup.set(entry.command, entry.category);
    }

    for (const command of registryCommands) {
      assert.ok(categoryLookup.has(command), `Command '${command}' is missing a manifest category`);
    }
  });

  it("references real coverage tests for every cycle-covered and read-preserves-redo entry", () => {
    const manifestEntries = flattenManifest().filter((entry) => entry.category === "cycle-covered" || entry.category === "read-preserves-redo");
    const missingCoverage: string[] = [];

    for (const entry of manifestEntries) {
      const manifestEntry = Object.values(UNDO_REDO_COVERAGE)
        .flatMap((group) => group.commands)
        .find((candidate) => candidate.command === entry.command);
      assert.ok(manifestEntry, `No manifest entry found for '${entry.command}'`);
      assert.ok(manifestEntry.test, `Coverage entry for '${entry.command}' is missing a test reference`);

      const testFileContent = readReferencedTestFile(manifestEntry.test.file);
      if (!hasExactTestInvocation(testFileContent, manifestEntry.test.name)) {
        missingCoverage.push(`${entry.command}: missing test "${manifestEntry.test.name}" in ${manifestEntry.test.file}`);
        continue;
      }

      if (!testFileContent.includes(entry.command)) {
        missingCoverage.push(`${entry.command}: test "${manifestEntry.test.name}" does not exercise command '${entry.command}'`);
      }
    }

    assert.deepEqual(missingCoverage, [], `Coverage manifest references missing or non-exercising tests:\n${missingCoverage.join("\n")}`);
  });

  it("authorizes explicit exceptions through a typed workflow allowlist, not free-text reasons", () => {
    const explicitExceptionEntries = flattenManifest().filter((entry) => entry.category === "explicit-exception");
    const violations: string[] = [];

    for (const entry of explicitExceptionEntries) {
      const manifestEntry = Object.values(UNDO_REDO_COVERAGE)
        .flatMap((group) => group.commands)
        .find((candidate) => candidate.command === entry.command);
      assert.ok(manifestEntry, `No manifest entry found for '${entry.command}'`);

      const workflow = manifestEntry.workflow;
      if (!workflow) {
        violations.push(`${entry.command}: explicit exception must declare a typed workflow`);
        continue;
      }
      if (!isExemptionWorkflow(workflow)) {
        violations.push(`${entry.command}: unknown exemption workflow '${workflow}'`);
        continue;
      }
      if (!exemptionWorkflowAllowsCommand(workflow, entry.command)) {
        violations.push(`${entry.command}: workflow '${workflow}' does not authorize command '${entry.command}'`);
      }
    }

    assert.deepEqual(violations, [], `Explicit exceptions must be authorized by a typed workflow allowlist:\n${violations.join("\n")}`);
  });

  it("classifies every undo-capture-exempt read-only command as read-preserves-redo", () => {
    const readPreservesRedo = new Set(UNDO_REDO_COVERAGE["read-preserves-redo"].commands.map((entry) => entry.command));
    const misclassified = sorted(READ_ONLY_COMMANDS.filter((command) => !readPreservesRedo.has(command)));

    assert.deepEqual(
      misclassified,
      [],
      `Commands exempted from undo capture as read-only must be classified read-preserves-redo: ${misclassified.join(", ")}`,
    );
  });
});
