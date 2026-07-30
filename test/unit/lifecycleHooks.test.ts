import { describe, it } from "node:test";
import assert from "node:assert/strict";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { runLifecycleHook } from "../../src/git/lifecycleHooks.js";

// runLifecycleHook decides whether to run a repo's own hook. The skip decisions
// are pure: they return before the helper touches the filesystem or spawns
// anything. These pin that directly against a hook that WOULD leave a trace,
// so a skip is proven by the absence of that trace rather than by trusting the
// returned entry. The command-level wiring that supplies these options is
// covered by test/component/lifecycle-hook-policy.test.ts, and the fact that a
// real hook process actually runs at the boundary stays in
// test/contracts/git/lifecycle-hook-checkout-boundary.test.ts.

interface HookDir {
  cwd: string;
  markerPath: string;
  cleanup: () => void;
}

function makeHookDir(): HookDir {
  const cwd = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hook-unit-")));
  const hooksDir = path.join(cwd, ".git", "hooks");
  nodeFs.mkdirSync(hooksDir, { recursive: true });
  const markerPath = path.join(cwd, "marker.txt");
  const hookPath = path.join(hooksDir, "post-merge");
  // Appends a line every time it runs, so "did not run" is observable.
  nodeFs.writeFileSync(hookPath, `#!/bin/sh\necho ran >> "${markerPath.replace(/\\/g, "/")}"\n`, "utf8");
  nodeFs.chmodSync(hookPath, 0o755);
  return {
    cwd,
    markerPath,
    cleanup: () => nodeFs.rmSync(cwd, { recursive: true, force: true }),
  };
}

function markerLines(markerPath: string): number {
  if (!nodeFs.existsSync(markerPath)) {
    return 0;
  }
  return nodeFs.readFileSync(markerPath, "utf8").match(/[^\r\n]+/g)?.length ?? 0;
}

describe("runLifecycleHook skip decisions", () => {
  it("skips for --no-hooks without running the hook", () => {
    const dir = makeHookDir();
    try {
      const entry = runLifecycleHook(dir.cwd, "post-merge", [], { noHooks: true, configEnabled: true });
      assert.equal(entry.hook, "post-merge");
      assert.equal(entry.ran, false);
      assert.equal(entry.skipped, "flag");
      assert.equal(entry.exitCode, 0);
      assert.equal(markerLines(dir.markerPath), 0, "the hook must not have run");
    } finally {
      dir.cleanup();
    }
  });

  it("skips when config disables lifecycle hooks, without running the hook", () => {
    const dir = makeHookDir();
    try {
      const entry = runLifecycleHook(dir.cwd, "post-merge", [], { configEnabled: false });
      assert.equal(entry.ran, false);
      assert.equal(entry.skipped, "config");
      assert.equal(markerLines(dir.markerPath), 0, "the hook must not have run");
    } finally {
      dir.cleanup();
    }
  });

  it("skips in preview mode without running the hook", () => {
    const dir = makeHookDir();
    try {
      const entry = runLifecycleHook(dir.cwd, "post-merge", [], { preview: true, configEnabled: true });
      assert.equal(entry.ran, false);
      assert.equal(entry.skipped, "preview");
      assert.equal(markerLines(dir.markerPath), 0, "the hook must not have run");
    } finally {
      dir.cleanup();
    }
  });

  it("reports a missing hook as skipped rather than as a failure", () => {
    const dir = makeHookDir();
    try {
      const entry = runLifecycleHook(dir.cwd, "post-checkout", [], { configEnabled: true });
      assert.equal(entry.ran, false);
      assert.equal(entry.skipped, "missing");
      assert.equal(entry.exitCode, 0);
    } finally {
      dir.cleanup();
    }
  });

  it("takes the flag decision ahead of the config decision", () => {
    // Both would skip, but the reported reason must be stable so the envelope
    // tells a user which control suppressed their hook.
    const dir = makeHookDir();
    try {
      const entry = runLifecycleHook(dir.cwd, "post-merge", [], { noHooks: true, configEnabled: false });
      assert.equal(entry.skipped, "flag");
      assert.equal(markerLines(dir.markerPath), 0, "the hook must not have run");
    } finally {
      dir.cleanup();
    }
  });
});
