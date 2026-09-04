// Lifecycle-hook policy: which control suppressed a hook, and that a suppressed
// hook never runs.
//
// These live on MemoryPal deliberately. runLifecycleHook returns for -k,
// config-disabled and preview BEFORE it resolves the hooks directory or spawns
// anything, so a suppressed hook never reaches a process and proving suppression
// needs no real git. What stays on the production PAL in
// test/contracts/git/lifecycle-hook-checkout-boundary.test.ts is the part only
// real git can show: that a hook process actually runs, exactly once, with the
// argument contract git specifies, and that a nonzero exit is a warning.
//
// The decision logic itself is pinned separately in
// test/unit/lifecycleHooks.test.ts.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import realFs from "node:fs";

import { TestRepo } from "./harness.js";
import { fs } from "../../src/platform/hostFs.js";
import { resolveRepoHooksPath } from "../../src/platform/proc.js";
import { setLifecycleHookProcessObserverForTests } from "../../src/git/lifecycleHooks.js";

interface HookEntry {
  hook: string;
  ran: boolean;
  skipped?: string;
}

function hookEntries(res: { stdout: string }): HookEntry[] {
  const parsed = /* SAFETY: asserted as { data?: { hooks?: HookEntry[] } }. */ JSON.parse(res.stdout) as { data?: { hooks?: HookEntry[] } };
  return parsed.data?.hooks ?? [];
}

function postCheckout(res: { stdout: string }): HookEntry | undefined {
  return hookEntries(res).find((h) => h.hook === "post-checkout");
}

/**
 * Give the repo its own post-checkout hook and return its marker path.
 *
 * Two ordering rules matter. The hook must be installed after the first sd
 * command, because auto-init establishes the workspace and decides where the
 * repo's hooks directory resolves to. And it must be written through the hostFs
 * seam: this lane swaps the filesystem as well as git, so a file written with
 * node:fs directly is invisible to the code under test.
 *
 * The body appends a line, so "the hook did not run" is observable rather than
 * merely reported.
 */
function installOwnHook(r: TestRepo, hookName = "post-checkout"): string {
  const hooksDir = resolveRepoHooksPath(r.cwd);
  fs.mkdirSync(hooksDir, { recursive: true });
  const markerPath = path.join(r.cwd, `${hookName}-marker.log`);
  fs.writeFileSync(
    path.join(hooksDir, hookName),
    `#!/bin/sh\necho ran >> "${markerPath.replace(/\\/g, "/")}"\n`,
    "utf8",
  );
  return markerPath;
}

function markerLines(markerPath: string): number {
  if (!fs.existsSync(markerPath)) {
    return 0;
  }
  return fs.readFileSync(markerPath, "utf8").toString().match(/[^\r\n]+/g)?.length ?? 0;
}

/** Put a commit on a new stream, so switching back moves HEAD and is a checkout. */
async function seedMovingStream(r: TestRepo): Promise<void> {
  const created = await r.runSd(["stream", "create", "alpha"]);
  assert.equal(created.status, 0, created.stderr);
  const opened = await r.open("add", ["stream.txt"], { content: "stream\n" });
  assert.equal(opened.status, 0, opened.stderr);
  const submitted = await r.runSd(["submit", "-d", "stream commit"]);
  assert.equal(submitted.status, 0, submitted.stderr);
}

async function newRepo(): Promise<TestRepo> {
  const r = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
  // Establish the workspace before the hook is installed.
  await r.runSd(["status"]);
  return r;
}

describe("lifecycle hook policy", () => {
  it("reports the post-checkout hook as skipped by flag for -k, and does not run it", async () => {
    const r = await newRepo();
    try {
      const markerPath = installOwnHook(r);
      await seedMovingStream(r);

      const switched = await r.runSd(["stream", "switch", "default", "-k"]);
      assert.equal(switched.status, 0, switched.stderr);

      const entry = postCheckout(switched);
      assert.ok(entry, `expected a post-checkout entry, got: ${JSON.stringify(hookEntries(switched))}`);
      assert.equal(entry!.ran, false);
      assert.equal(entry!.skipped, "flag");
      assert.equal(markerLines(markerPath), 0, "the hook must not have run");
    } finally {
      r.destroy();
    }
  });

  it("reports the post-checkout hook as skipped by config when lifecycleHooks.enabled is false, and does not run it", async () => {
    const r = await newRepo();
    try {
      const markerPath = installOwnHook(r);
      const disabled = await r.runSd(["config", "set", "-e", "lifecycleHooks.enabled", "false"]);
      assert.equal(disabled.status, 0, disabled.stderr);

      await seedMovingStream(r);

      const switched = await r.runSd(["stream", "switch", "default"]);
      assert.equal(switched.status, 0, switched.stderr);

      const entry = postCheckout(switched);
      assert.ok(entry, `expected a post-checkout entry, got: ${JSON.stringify(hookEntries(switched))}`);
      assert.equal(entry!.ran, false);
      assert.equal(entry!.skipped, "config");
      assert.equal(markerLines(markerPath), 0, "the hook must not have run");
    } finally {
      r.destroy();
    }
  });

  it("reports the internal post-checkout hook when deleting the current stream", async () => {
    const r = await newRepo();
    try {
      const markerPath = installOwnHook(r);
      await seedMovingStream(r);

      const deleted = await r.runSd(["stream", "delete", "alpha", "-k"]);
      assert.equal(deleted.status, 0, deleted.stderr);

      const entry = postCheckout(deleted);
      assert.ok(entry, `expected a post-checkout entry, got: ${JSON.stringify(hookEntries(deleted))}`);
      assert.equal(entry!.ran, false);
      assert.equal(entry!.skipped, "flag");
      assert.equal(markerLines(markerPath), 0, "the hook must not have run");
    } finally {
      r.destroy();
    }
  });

  it("reports no lifecycle hook at all for a non-moving stream switch", async () => {
    const r = await newRepo();
    try {
      const markerPath = installOwnHook(r);
      // Starting a stream forks at the current commit and leaves the worktree
      // alone, so there is no checkout for a post-checkout hook to belong to.
      const created = await r.runSd(["stream", "create", "alpha"]);
      assert.equal(created.status, 0, created.stderr);

      assert.deepEqual(
        hookEntries(created),
        [],
        "a non-moving stream switch must not report a post-checkout hook at all",
      );
      assert.equal(markerLines(markerPath), 0, "the hook must not have run");
    } finally {
      r.destroy();
    }
  });

  it("surfaces lifecycleHooks.enabled through sd config list", async () => {
    const r = await newRepo();
    try {
      const defaulted = await r.runSd(["config", "list"]);
      assert.equal(defaulted.status, 0, defaulted.stderr);
      assert.match(defaulted.stdout, /lifecycleHooks\.enabled/);
      // Absent config means hooks are on, so the boundary behaviour survives a
      // repo that never sets the key.
      assert.match(defaulted.stdout, /"lifecycleHooks\.enabled"[^}]*"value":\s*"true"/);

      const disabled = await r.runSd(["config", "set", "-e", "lifecycleHooks.enabled", "false"]);
      assert.equal(disabled.status, 0, disabled.stderr);

      const listed = await r.runSd(["config", "list"]);
      assert.equal(listed.status, 0, listed.stderr);
      assert.match(listed.stdout, /"lifecycleHooks\.enabled"[^}]*"value":\s*"false"/);
    } finally {
      r.destroy();
    }
  });
});

function memGit(r: TestRepo, args: string[], context: string): void {
  const result = r.runGit(args);
  assert.equal(result.status, 0, `${context}\n${result.stderr || result.stdout}`);
}

interface PullFixture {
  repo: TestRepo;
  upstream: TestRepo;
  markerPath: string;
  scratch: string;
}

/**
 * A repo whose origin is one commit ahead, so `sd pull` fast-forwards and
 * reaches the post-merge hook boundary.
 *
 * ORDERING MATTERS: the remote must be attached before the first sd command.
 * soda snapshots local git config once per process, so a `remote add` issued
 * after any sd command is invisible and `sd push` reports no origin configured.
 */
async function createPullFixture(): Promise<PullFixture> {
  const scratch = realFs.realpathSync(realFs.mkdtempSync(path.join(os.tmpdir(), "soda-hook-policy-")));
  const remote = path.join(scratch, "remote.git");

  const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
  memGit(repo, ["init", "--bare", remote], "init bare remote");
  memGit(repo, ["remote", "add", "origin", remote], "add origin");

  await repo.runSd(["status"]);
  const markerPath = installOwnHook(repo, "post-merge");
  const seeded = await repo.runSd(["push"]);
  assert.equal(seeded.status, 0, seeded.stderr);

  // A second clone advances origin independently of the repo under test.
  const upstream = new TestRepo();
  memGit(upstream, ["remote", "add", "origin", remote], "clone: add origin");
  memGit(upstream, ["fetch", "-q", "origin", "main"], "clone: fetch main");
  memGit(upstream, ["checkout", "-q", "origin/main"], "clone: checkout origin/main");
  upstream.writeFile("upstream.txt", "advance\n");
  memGit(upstream, ["add", "upstream.txt"], "clone: stage advance");
  memGit(upstream, ["commit", "-qm", "upstream advance"], "clone: commit advance");
  memGit(upstream, ["push", "-q", "origin", "HEAD:refs/heads/main"], "clone: push advance");

  return { repo, upstream, markerPath, scratch };
}

function destroyPullFixture(f: PullFixture): void {
  f.repo.destroy();
  f.upstream.destroy();
  realFs.rmSync(f.scratch, { recursive: true, force: true });
}

/** Clear any hook trace left by fixture setup, so an assertion measures only the pull. */
function resetMarker(f: PullFixture): void {
  if (fs.existsSync(f.markerPath)) {
    fs.rmSync(f.markerPath, { force: true });
  }
}

function postMerge(res: { stdout: string }): HookEntry | undefined {
  return hookEntries(res).find((h) => h.hook === "post-merge");
}

describe("lifecycle hook policy on the pull boundary", () => {
  it("reports the post-merge hook as skipped by flag for -k, and does not run it", async () => {
    const f = await createPullFixture();
    try {
      resetMarker(f);
      const pull = await f.repo.runSd(["pull", "-k"]);
      assert.equal(pull.status, 0, pull.stdout + pull.stderr);

      const entry = postMerge(pull);
      assert.ok(entry, `expected a post-merge entry, got: ${JSON.stringify(hookEntries(pull))}`);
      assert.equal(entry!.ran, false);
      assert.equal(entry!.skipped, "flag");
      assert.equal(markerLines(f.markerPath), 0, "the hook must not have run");
    } finally {
      destroyPullFixture(f);
    }
  });

  it("reports the post-merge hook as skipped by preview for -n, and does not run it", async () => {
    const f = await createPullFixture();
    try {
      resetMarker(f);
      const pull = await f.repo.runSd(["pull", "-n"]);
      assert.equal(pull.status, 0, pull.stdout + pull.stderr);

      const entry = postMerge(pull);
      assert.ok(entry, `expected a post-merge entry, got: ${JSON.stringify(hookEntries(pull))}`);
      assert.equal(entry!.ran, false);
      assert.equal(entry!.skipped, "preview");
      assert.equal(markerLines(f.markerPath), 0, "the hook must not have run");
    } finally {
      destroyPullFixture(f);
    }
  });

  it("reports the post-merge hook as skipped by config when lifecycleHooks.enabled is false, and does not run it", async () => {
    const f = await createPullFixture();
    try {
      const disabled = await f.repo.runSd(["config", "set", "-e", "lifecycleHooks.enabled", "false"]);
      assert.equal(disabled.status, 0, disabled.stderr);

      resetMarker(f);
      const pull = await f.repo.runSd(["pull"]);
      assert.equal(pull.status, 0, pull.stdout + pull.stderr);

      const entry = postMerge(pull);
      assert.ok(entry, `expected a post-merge entry, got: ${JSON.stringify(hookEntries(pull))}`);
      assert.equal(entry!.ran, false);
      assert.equal(entry!.skipped, "config");
      assert.equal(markerLines(f.markerPath), 0, "the hook must not have run");
    } finally {
      destroyPullFixture(f);
    }
  });

  it("reports no lifecycle hook for an already-up-to-date pull and does not attempt another hook process", async () => {
    const f = await createPullFixture();
    try {
      let processAttempts = 0;
      setLifecycleHookProcessObserverForTests(() => {
        processAttempts += 1;
      });

      const firstPull = await f.repo.runSd(["pull"]);
      assert.equal(firstPull.status, 0, firstPull.stdout + firstPull.stderr);
      assert.equal(processAttempts, 1, "the fast-forward pull must attempt one hook process");

      const secondPull = await f.repo.runSd(["pull"]);
      assert.equal(secondPull.status, 0, secondPull.stdout + secondPull.stderr);
      assert.equal(processAttempts, 1, "the up-to-date pull must not attempt another hook process");

      assert.deepStrictEqual(
        hookEntries(secondPull),
        [],
        "an already-up-to-date pull must not report a lifecycle hook entry",
      );
    } finally {
      setLifecycleHookProcessObserverForTests();
      destroyPullFixture(f);
    }
  });
});
