import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
const conflictsDoc = readFileSync(path.join(repoRoot, "docs/CONFLICTS.md"), "utf8");
const normalizedConflictsDoc = conflictsDoc.replace(/\s+/g, " ");

const requiredOrigins = [
  "pull",
  "sync-step",
  "stream-merge",
  "branch-divergence",
  "sidequest-refresh",
  "sidequest-finish",
  "carry",
];

const requiredSchemaFields = [
  "origin",
  "finalizer",
  "sideRefs",
  "targetRefs",
  "restoreData",
  "mutationBoundary",
  "staleStateMetadata",
  "locking",
  "journalOrdering",
  "partialResolutionGuardrails",
];

const requiredOperations = [
  "sd pull",
  "sd sync",
  "sd merge <stream>",
  "sd sidequest refresh <name>",
  "sd sidequest finish <name>",
  "Pending-work carry",
];

const guardrailPhrases = [
  "No partial resolution may finalize",
  "Abort restores the pre-transaction state",
  "writes remain inside the mutation boundary",
  "staleStateMetadata check must fail closed",
  "journalOrdering are mandatory",
  "edited markers",
  "binary/delete/rename",
  "staged changes",
  "untracked overwrites",
  "moved remotes",
  "push failures",
  "continue cannot publish or advance refs ambiguously",
  "fail before mutating refs",
];

const blockedCommands = [
  "submit",
  "second pull",
  "second sync",
  "second merge",
  "sidequest finish",
];

describe("conflicts documentation contract", () => {
  it("documents the unified conflict transaction contract and guardrails", () => {
    assert.match(conflictsDoc, /## Unified conflict transaction contract/i, "docs should define the unified contract section");

    for (const origin of requiredOrigins) {
      assert.match(conflictsDoc, new RegExp(`"${origin}"`, "i"), `docs should mention the ${origin} origin`);
    }

    for (const field of requiredSchemaFields) {
      assert.match(conflictsDoc, new RegExp(`\\b${field}\\b`, "i"), `docs should define the ${field} schema field`);
    }

    for (const operation of requiredOperations) {
      assert.match(conflictsDoc, new RegExp(operation.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i"), `docs should list ${operation} in the command/state matrix`);
    }

    for (const phrase of guardrailPhrases) {
      assert.match(normalizedConflictsDoc, new RegExp(phrase.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i"), `docs should document the guardrail phrase: ${phrase}`);
    }

    for (const command of blockedCommands) {
      assert.match(normalizedConflictsDoc, new RegExp(command.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "i"), `docs should document blocked command behavior for ${command}`);
    }
  });
});
