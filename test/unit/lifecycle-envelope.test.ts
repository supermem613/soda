import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { buildLifecycleEnvelopeFromBase } from "../../src/commands/reconcileShared.js";
import type { LifecycleHookEntry } from "../../src/git/lifecycleHooks.js";

// Nonzero-exit-as-warning is pure envelope mapping. Contract cards no longer
// pay a second PRODUCT stream/pull only to re-prove this string.

function entry(partial: Partial<LifecycleHookEntry> & Pick<LifecycleHookEntry, "hook" | "exitCode" | "ran">): LifecycleHookEntry {
  return {
    durationMs: 1,
    outputPreview: "hook marker",
    ...partial,
  };
}

function withHookRepo(hookName: string, fn: (cwd: string) => void): void {
  const cwd = mkdtempSync(path.join(tmpdir(), "soda-lifecycle-envelope-"));
  try {
    const hooksDir = path.join(cwd, ".git", "hooks");
    mkdirSync(hooksDir, { recursive: true });
    writeFileSync(path.join(hooksDir, hookName), "#!/bin/sh\n", "utf8");
    fn(cwd);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

describe("buildLifecycleEnvelopeFromBase", () => {
  it("keeps status ok and adds a warning when a ran hook exits nonzero", () => {
    withHookRepo("post-checkout", (cwd) => {
      const base = JSON.stringify({ ok: true, command: "stream", data: { name: "default" } });
      const out = buildLifecycleEnvelopeFromBase(
        "stream",
        base,
        [entry({ hook: "post-checkout", ran: true, exitCode: 3 })],
        cwd,
        "post-checkout",
      );
      const parsed = /* SAFETY: asserted as { status?: string; warning?: string; data?: { hooks?: Array<{ hook: string; exitCode: number }> }; }. */ JSON.parse(out) as {
        status?: string;
        warning?: string;
        data?: { hooks?: Array<{ hook: string; exitCode: number }> };
      };
      assert.equal(parsed.status, "ok");
      assert.equal(parsed.warning, "post-checkout hook exited 3");
      assert.equal(parsed.data?.hooks?.[0]?.exitCode, 3);
    });
  });

  it("omits warning when every ran hook exits zero", () => {
    withHookRepo("post-merge", (cwd) => {
      const base = JSON.stringify({ ok: true, command: "pull", data: {} });
      const out = buildLifecycleEnvelopeFromBase(
        "pull",
        base,
        [entry({ hook: "post-merge", ran: true, exitCode: 0 })],
        cwd,
        "post-merge",
      );
      const parsed = /* SAFETY: asserted as { warning?: string; status?: string }. */ JSON.parse(out) as { warning?: string; status?: string };
      assert.equal(parsed.status, "ok");
      assert.equal(parsed.warning, undefined);
    });
  });
});
