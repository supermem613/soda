import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../..", import.meta.url));

// Any subprocess primitive (child_process: spawn/spawnSync/exec/execFile/fork)
// bypasses the PAL. The interop-only ProductionPal confines it to proc.ts;
// tests keep a frozen allow-list of memgit and interop oracles. The list is
// enumerated, never a prefix: a NEW file touching child_process fails this guard
// and forces a review so production routes through the PAL and new tests drive
// sd, not raw git.
const ALLOW = new Set([
  "src/platform/proc.ts",
  // the guards themselves reference child_process to scan for it
  "test/unit/no-bypass.test.ts",
  "test/unit/no-spawn-bypass.test.ts",
  // memgit parity oracles
  "test/unit/memgit-backend.test.ts",
  "test/unit/memgit-history.test.ts",
  "test/unit/memgit-objects.test.ts",
  "test/unit/memgit-porcelain.test.ts",
  "test/unit/memgit-repo.test.ts",
  "test/unit/memgit-resolve.test.ts",
  "test/unit/diff-parity.test.ts",
  "test/unit/mergefile-parity.test.ts",
  "test/unit/test-runner.test.ts",
  // interop harness + scenarios pinned to the ProductionPal until their oracle is sd
  "test/e2e/harness.ts",
  "test/golden/scenarios.ts",
  "test/integration/blackbox-capture.test.ts",
  "test/integration/vscode-extension-build.test.ts",
  "test/interop/git-assumptions-guard.test.ts",
  "test/interop/sd-git-concurrency.test.ts",
  "test/interop/sd-git-real-fixtures.test.ts",
  "test/interop/sd-git-submit-crash.test.ts",
  "test/interop/sd-git-sync-two-way.test.ts",
  "test/interop/sd-git-sync-contention.test.ts",
  "test/interop/sd-git-sync-edge.test.ts",
  "test/e2e/scenarios/chunk-rerere-moat.test.ts",
  "test/e2e/scenarios/oh-my-posh.test.ts",
  "test/e2e/scenarios/pull-stream-branch-divergence.test.ts",
  "test/e2e/scenarios/pull-stream-carry.test.ts",
  "test/e2e/scenarios/pull-stream-rebase.test.ts",
  "test/e2e/scenarios/route-laziness.test.ts",
  "test/e2e/scenarios/sidequest-orphan.test.ts",
  "test/e2e/scenarios/stream-publish.test.ts",
  "test/e2e/scenarios/vdiff-html.test.ts",
  "test/e2e/scenarios/vdiff-merge.test.ts",
]);

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    if (e.name === "node_modules" || e.name === "dist") {
      continue;
    }
    const full = path.join(dir, e.name);
    if (e.isDirectory()) {
      out.push(...walk(full));
    } else if (e.isFile() && e.name.endsWith(".ts")) {
      out.push(full);
    }
  }
  return out;
}

describe("subprocess bypass guard", () => {
  it("only allow-listed files touch child_process; new bypasses fail", () => {
    const users = [...walk(path.join(root, "src")), ...walk(path.join(root, "test"))]
      .filter((f) => /child_process/.test(readFileSync(f, "utf8")))
      .map((f) => path.relative(root, f).split(path.sep).join("/"))
      .sort();

    assert.ok(users.includes("src/platform/proc.ts"), "proc.ts is the production spawn seam");
    const offenders = users.filter((f) => !ALLOW.has(f));
    assert.deepEqual(offenders, [], `new subprocess bypass; route through pal/sd: ${offenders.join(", ")}`);
  });
});
