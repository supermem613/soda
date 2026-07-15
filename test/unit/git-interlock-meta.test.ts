import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  compareAndSwapGitInterlockProvenance,
  readGitInterlockProvenance,
  recordGitInterlockProvenance,
} from "../../src/git/interlockMeta.js";
import { gitInterlockHooksDir, repoWorkspaceDir } from "../../src/workspace/paths.js";

describe("git interlock provenance metadata", () => {
  it("round-trips prior hooks path metadata and detects changed current config", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-interlock-meta-"));
    const repoRoot = path.join(dir, "repo");
    fs.mkdirSync(path.join(repoRoot, ".git"), { recursive: true });

    const workspaceDir = repoWorkspaceDir(repoRoot);
    const hooksDir = gitInterlockHooksDir(workspaceDir);
    fs.mkdirSync(hooksDir, { recursive: true });

    const priorHooksPath = "../custom-hooks";
    const resolvedHooksPath = path.resolve(repoRoot, priorHooksPath);
    const capturedAt = "2025-01-02T03:04:05.000Z";
    const restorationToken = "token-123";
    const generation = 7;

    const record = recordGitInterlockProvenance({
      repoRoot,
      workspaceDir,
      priorHooksPath,
      scope: "local",
      generation,
      capturedAt,
      restorationToken,
      currentConfig: "existing-config",
    });

    assert.deepStrictEqual(record, {
      priorHooksPath,
      resolvedHooksPath,
      scope: "local",
      generation,
      capturedAt,
      restorationToken,
    });

    assert.deepStrictEqual(readGitInterlockProvenance({ repoRoot, workspaceDir }), {
      priorHooksPath,
      resolvedHooksPath,
      scope: "local",
      generation,
      capturedAt,
      restorationToken,
    });

    assert.equal(
      compareAndSwapGitInterlockProvenance({
        repoRoot,
        workspaceDir,
        currentConfig: "existing-config",
        replacement: {
          priorHooksPath,
          resolvedHooksPath,
          scope: "local",
          generation: generation + 1,
          capturedAt: "2025-01-02T03:05:06.000Z",
          restorationToken: "token-456",
        },
      }),
      true,
    );

    assert.equal(
      compareAndSwapGitInterlockProvenance({
        repoRoot,
        workspaceDir,
        currentConfig: "changed-config",
        replacement: {
          priorHooksPath,
          resolvedHooksPath,
          scope: "local",
          generation: generation + 2,
          capturedAt: "2025-01-02T03:06:07.000Z",
          restorationToken: "token-789",
        },
      }),
      false,
    );
  });
});
