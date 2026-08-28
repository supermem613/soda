import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import * as doctorAudit from "../../src/doctor/audit.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../../src/domain/runtime-type.js";

function writeJson<TUnparsed>(filePath: string, value: TUnparsed): void {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(filePath, `${JSON.stringify(value, null, 2)}\n`);
}

function ledgerName<TUnparsed>(entry: TUnparsed): string | null {
  if (isRuntimeString(entry)) {
    return entry;
  }
  if (!entry || !isObjectOrNull(entry)) {
    return null;
  }
  const record = /* SAFETY: asserted as JsonObject. */ entry as JsonObject;
  for (const key of ["name", "worktreeName", "ledgerName", "id"]) {
    if (isRuntimeString(record[key])) {
      return record[key];
    }
  }
  if (isRuntimeString(record.path)) {
    return path.basename(record.path);
  }
  return null;
}

function warningText<TUnparsed>(entry: TUnparsed): string {
  if (!entry || !isObjectOrNull(entry)) {
    return "";
  }
  const record = /* SAFETY: asserted as JsonObject. */ entry as JsonObject;
  for (const key of ["warningReason", "warning", "reason", "detail"]) {
    if (isRuntimeString(record[key])) {
      return record[key];
    }
  }
  return "";
}

describe("classifies orphaned worktree ledgers", () => {
  it("classifies orphaned worktree ledgers", () => {
    const repoRoot = fs.mkdtempSync(path.join(os.tmpdir(), "doctor-orphan-ledgers-"));
    try {
      fs.mkdirSync(path.join(repoRoot, ".git"), { recursive: true });

      const worktreesDir = path.join(repoRoot, ".sd", "worktrees");
      const liveWorktreeDir = path.join(worktreesDir, "live-name");
      const plainOrphanDir = path.join(worktreesDir, "plain-orphan");
      const pendingOrphanDir = path.join(worktreesDir, "pending-orphan");

      fs.mkdirSync(liveWorktreeDir, { recursive: true });
      fs.mkdirSync(plainOrphanDir, { recursive: true });
      fs.mkdirSync(pendingOrphanDir, { recursive: true });

      writeJson(path.join(repoRoot, ".sd", "streams.json"), {
        schemaVersion: 4,
        streams: {
          default: {
            name: "default",
            createdAt: "2024-01-01T00:00:00.000Z",
          },
        },
        current: {
          "live-name": "default",
        },
        defaultBranch: "main",
      });
      writeJson(path.join(pendingOrphanDir, "pending.json"), {
        version: 2,
        changelists: {
          default: {
            description: "",
            files: [
              {
                workspacePath: "docs/notes.md",
                depotPath: "//depot/docs/notes.md",
                action: "edit",
                type: "text",
                haveRev: "1",
                openedAt: "2024-01-01T00:00:00.000Z",
              },
            ],
            createdAt: "2024-01-01T00:00:00.000Z",
            updatedAt: "2024-01-01T00:00:00.000Z",
          },
        },
      });

      const result = doctorAudit.auditOrphanedWorktreeLedgers(repoRoot);
      const reclaimable = Array.isArray(result.reclaimable) ? result.reclaimable : [];
      const retained = Array.isArray(result.retained) ? result.retained : [];

      const reclaimableNames = reclaimable.map(ledgerName).filter((name): name is string => Boolean(name));
      const retainedNames = retained.map(ledgerName).filter((name): name is string => Boolean(name));
      const retainedWarnings = retained.map(warningText).filter(Boolean);

      assert.ok(reclaimableNames.includes("plain-orphan"), "expected plain orphan to be reclaimable");
      assert.ok(retainedNames.includes("pending-orphan"), "expected pending-bearing orphan to be retained");
      assert.ok(retainedWarnings.some((warning) => /pending|changelist|files/i.test(warning)), "expected retained warning to mention pending work");
      assert.ok(!reclaimableNames.includes("live-name"), "live ledger should not be reclaimable");
      assert.ok(!retainedNames.includes("live-name"), "live ledger should not be retained");
    } finally {
      fs.rmSync(repoRoot, { recursive: true, force: true });
    }
  });
});
