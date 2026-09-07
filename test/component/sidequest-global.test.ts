// Global sidequests — the executable spec for running sidequest verbs from
// OUTSIDE any git repo.
//
// Sidequests are conceptually global: an agent should be able to list, locate,
// and abandon them from anywhere, not only from inside the repo that started
// them. They live in ONE registry at `~/.sd/sidequests.json`, default their
// worktrees to `~/.sd/sidequests/<name>`, and carry a `repoRoot` backlink so the
// global verbs can reach back into the origin repo. `start`/`finish` stay
// repo-bound; `list`/`path`/`abandon` run with no repo context required.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { mutateGlobalSidequests, readGlobalSidequests } from "../../src/workspace/globalSidequests.js";
import { ensureRepoIdentity } from "../../src/workspace/repoIdentity.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { writeUnsubmitTransaction } from "../../src/workspace/unsubmitTransaction.js";
import { TestRepo } from "./harness.js";

/** A throwaway directory guaranteed not to be inside any git repo. */
function nonRepoDir(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-elsewhere-")));
}

async function registerSidequestEntry(
  homeDir: string,
  repo: TestRepo,
  name: string,
  state: "active" | "orphaned",
): Promise<void> {
  const entryPath = path.join(homeDir, ".sd", "sidequests", name);
  fs.mkdirSync(entryPath, { recursive: true });
  await mutateGlobalSidequests(homeDir, (registry) => {
    registry.sidequests[name] = {
      name,
      path: entryPath,
      wtName: `${name}-wt`,
      originWtName: `${name}-origin-wt`,
      repoRoot: repo.cwd,
      repoIdentity: ensureRepoIdentity(repo.cwd),
      stream: `${name}-stream`,
      originStream: `${name}-origin-stream`,
      originRef: "refs/heads/main",
      baseSha: "0000000000000000000000000000000000000000",
      state,
      createdAt: new Date().toISOString(),
    };
  });
}

describe("sd sidequest — global, repo-free verbs", () => {
  it("reclaim reports existing removal outcomes and retains pinned orphans", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const targetPath = path.join(r.home, ".sd", "sidequests", "pinned-orphan");
      await registerSidequestEntry(r.home, r, "pinned-orphan", "orphaned");

      const reclaim = await r.runSdIn(targetPath, ["sidequest", "reclaim", "pinned-orphan"]);
      assert.equal(reclaim.status, 1, `reclaim should fail when the worktree is pinned by its cwd: ${reclaim.stderr || reclaim.stdout}`);
      type AssertionContract = {
        ok: boolean;
        error: string;
        detail?: { command: string; results: Array<{ name: string; path: string; status: string }> };
      };
const payload = /* SAFETY: asserted as AssertionContract. */ JSON.parse(reclaim.stdout) as AssertionContract;
      assert.equal(payload.ok, false, "retained orphan reclaim should surface an error envelope");
      assert.ok(payload.detail, "retained reclaim should include a detail payload");
      assert.deepEqual(payload.detail, {
        command: "sidequest",
        results: [{ name: "pinned-orphan", path: targetPath, status: "retained" }],
      });
    } finally {
      r.destroy();
    }
  });

  it("unnamed batch reclaim exits nonzero when a retained orphan is present without rolling back removed work", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const pinnedPath = path.join(r.home, ".sd", "sidequests", "pinned-orphan");
      const removablePath = path.join(r.home, ".sd", "sidequests", "removable-orphan");
      await registerSidequestEntry(r.home, r, "pinned-orphan", "orphaned");
      await registerSidequestEntry(r.home, r, "removable-orphan", "orphaned");

      const reclaim = await r.runSdIn(pinnedPath, ["sidequest", "reclaim"]);
      assert.equal(reclaim.status, 1, `batch reclaim should fail when any retained orphan remains: ${reclaim.stderr || reclaim.stdout}`);
      type AssertionContract2 = {
        ok: boolean;
        error: string;
        detail?: { command: string; results: Array<{ name: string; path: string; status: string }> };
      };
const payload = /* SAFETY: asserted as AssertionContract2. */ JSON.parse(reclaim.stdout) as AssertionContract2;
      assert.equal(payload.ok, false, "batch reclaim should surface an error envelope when retained work remains");
      assert.ok(payload.detail, "batch reclaim should include retained detail");
      assert.equal(payload.detail?.command, "sidequest", "batch reclaim error detail should identify the sidequest command");
      assert.deepEqual(payload.detail?.results, [
        { name: "pinned-orphan", path: pinnedPath, status: "retained" },
        { name: "removable-orphan", path: removablePath, status: "removed" },
      ], "batch reclaim error detail should include a sorted per-target receipt for every selected target");

      const registry = readGlobalSidequests(r.home).sidequests;
      assert.equal(registry["pinned-orphan"]?.state, "orphaned", "retained orphan must stay registered as orphaned");
      assert.equal(registry["removable-orphan"], undefined, "removable orphan should be removed from the registry");
      assert.ok(fs.existsSync(pinnedPath), "retained orphan worktree should remain on disk");
      assert.ok(!fs.existsSync(removablePath), "removable orphan worktree should be removed from disk");
    } finally {
      r.destroy();
    }
  });

  it("defaults a started sidequest's worktree into the global ~/.sd/sidequests dir", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const rec = JSON.parse(start.stdout).data.find((d: { name?: string }) => d.name === "feat");
      const expected = path.join(r.home, ".sd", "sidequests", "feat");
      assert.equal(rec.path, expected, "the worktree lands under the global ~/.sd/sidequests root");
      assert.ok(fs.existsSync(expected), "the global sidequest worktree exists on disk");
      assert.ok(
        fs.existsSync(path.join(r.home, ".sd", "sidequests.json")),
        "the global registry is written under ~/.sd",
      );
    } finally {
      r.destroy();
    }
  });

  it("lists, locates, and abandons sidequests from outside any repo", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const elsewhere = nonRepoDir();
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = JSON.parse(start.stdout).data.find((d: { name?: string }) => d.name === "feat").path;

      // list from a directory that is not a git repo: it must succeed (no
      // notInRepo error) and surface the sidequest with its repoRoot backlink.
      const list = await r.runSdIn(elsewhere, ["sidequest", "list"]);
      assert.equal(list.status, 0, `list outside a repo failed: ${list.stderr || list.stdout}`);
      type AssertionContract3 = {
        ok: boolean;
        data: Array<{ name: string; path: string; repoRoot: string }>;
      };
const listed = /* SAFETY: asserted as AssertionContract3. */ JSON.parse(list.stdout) as AssertionContract3;
      assert.ok(listed.ok, "list emits an ok envelope outside a repo");
      const entry = listed.data.find((d) => d.name === "feat");
      assert.ok(entry, "the sidequest is listed from outside any repo");
      assert.equal(entry!.repoRoot, r.cwd, "the listed entry backlinks to its origin repo root");

      // path from outside a repo resolves the worktree location.
      const loc = await r.runSdIn(elsewhere, ["sidequest", "path", "feat"]);
      assert.equal(loc.status, 0, `path outside a repo failed: ${loc.stderr || loc.stdout}`);
      assert.equal(JSON.parse(loc.stdout).data[0].path, sqPath, "path returns the worktree path from anywhere");

      // abandon from outside a repo removes the worktree and the registry entry.
      const abandon = await r.runSdIn(elsewhere, ["sidequest", "abandon", "feat"]);
      assert.equal(abandon.status, 0, `abandon outside a repo failed: ${abandon.stderr || abandon.stdout}`);
      assert.equal(JSON.parse(abandon.stdout).data[0].status, "abandoned", "abandon reports the abandoned status");
      assert.ok(!fs.existsSync(sqPath), "the abandoned worktree is gone from disk");

      const after = await r.runSdIn(elsewhere, ["sidequest", "list"]);
      assert.equal(after.status, 0, "list still succeeds outside a repo after abandon");
      assert.equal(
        JSON.parse(after.stdout).data.find((d: { name: string }) => d.name === "feat"),
        undefined,
        "the abandoned sidequest no longer appears",
      );
    } finally {
      r.destroy();
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });

  it("refuses to abandon a registry-resolved sidequest while unsubmit recovery is incomplete", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"], ["next.txt", "v2\n", "c2"]] });
    const elsewhere = nonRepoDir();
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const entry = readGlobalSidequests(r.home).sidequests["feat"];
      assert.ok(entry, "sidequest is registered");
      const oldTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parent = r.runGit(["rev-parse", "HEAD^"]).stdout.trim();
      writeUnsubmitTransaction(repoWorkspaceDir(r.cwd), entry!.wtName, {
        version: 1,
        operationId: "sidequest-guard",
        targetRef: "refs/heads/main",
        stream: null,
        oldTip,
        parent,
        expected: [],
        changelist: "1",
        recoveryRef: "refs/sd/recovery/unsubmit/sidequest-guard",
        phase: "prepared",
        createdAt: new Date().toISOString(),
        updatedAt: new Date().toISOString(),
      });

      const abandon = await r.runSdIn(elsewhere, ["sidequest", "abandon", "feat", "-f"]);
      assert.notEqual(abandon.status, 0, "abandon must refuse while recovery is incomplete");
      assert.match(JSON.parse(abandon.stdout).error, /unsubmit operation sidequest-guard is incomplete/i);
      assert.ok(fs.existsSync(entry!.path), "the blocked sidequest remains on disk");
    } finally {
      r.destroy();
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });

  it("abandons a sidequest whose origin git dir is gone without an internal error", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const elsewhere = nonRepoDir();
    try {
      const start = await r.runSd(["sidequest", "start", "feat"]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = JSON.parse(start.stdout).data.find((d: { name?: string }) => d.name === "feat").path;

      // Live bug: origin .git and the worktree are already gone, but the global
      // registry still names them. Abandon must drop the entry, not crash in
      // mainGitDir's uncaught stat of origin/.git.
      fs.rmSync(path.join(r.cwd, ".git"), { recursive: true, force: true });
      fs.rmSync(sqPath, { recursive: true, force: true });

      const abandon = await r.runSdIn(elsewhere, ["sidequest", "abandon", "feat", "-f"]);
      assert.equal(abandon.status, 0, `abandon with missing origin failed: ${abandon.stderr || abandon.stdout}`);
      assert.doesNotMatch(abandon.stderr, /internal error/);
      type AssertionContractMissingOrigin = { ok: boolean; data: Array<{ status: string; name: string }> };
      const payload = /* SAFETY: asserted as AssertionContractMissingOrigin. */ JSON.parse(abandon.stdout) as AssertionContractMissingOrigin;
      assert.ok(payload.ok, "abandon emits an ok envelope when the origin git dir is gone");
      assert.equal(payload.data[0].status, "abandoned", "abandon reports abandoned after dropping a missing-origin husk");
      assert.equal(payload.data[0].name, "feat");
      assert.equal(readGlobalSidequests(r.home).sidequests["feat"], undefined, "the registry no longer lists the abandoned sidequest");
    } finally {
      r.destroy();
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });

  it("rejects a sidequest name already in use anywhere (global uniqueness)", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await r.runSd(["sidequest", "start", "feat"])).status, 0, "first start with a fresh name succeeds");

      const dup = await r.runSd(["sidequest", "start", "feat"]);
      assert.notEqual(dup.status, 0, "a second start with the same name fails");
      type AssertionContract4 = { ok: boolean; error: string };
const err = /* SAFETY: asserted as AssertionContract4. */ JSON.parse(dup.stdout) as AssertionContract4;
      assert.equal(err.ok, false, "the duplicate start emits an error envelope");
      assert.match(err.error, /already exists/, "the error explains the name is taken");
    } finally {
      r.destroy();
    }
  });

  it("abandon -o reclaims only the matching owned sidequest from outside a repo", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const elsewhere = nonRepoDir();
    try {
      const aliceStart = await r.runSd(["sidequest", "start", "feat", "-o", "alice"]);
      assert.equal(aliceStart.status, 0, `start for alice failed: ${aliceStart.stderr || aliceStart.stdout}`);
      const bobStart = await r.runSd(["sidequest", "start", "other", "-o", "bob"]);
      assert.equal(bobStart.status, 0, `start for bob failed: ${bobStart.stderr || bobStart.stdout}`);

      const abandon = await r.runSdIn(elsewhere, ["sidequest", "abandon", "feat", "-o", "alice"]);
      assert.equal(abandon.status, 0, `abandon -o from outside a repo failed: ${abandon.stderr || abandon.stdout}`);

      const after = await r.runSdIn(elsewhere, ["sidequest", "list"]);
      assert.equal(after.status, 0, "list outside a repo still succeeds after owner-scoped abandon");
      type AssertionContract5 = { data: Array<{ name: string }> };
const listed = /* SAFETY: asserted as AssertionContract5. */ JSON.parse(after.stdout) as AssertionContract5;
      assert.ok(!listed.data.some((d) => d.name === "feat"), "abandon -o removes the matching owned sidequest");
      assert.ok(listed.data.some((d) => d.name === "other"), "abandon -o leaves other owned sidequests intact");
    } finally {
      r.destroy();
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });

  it("reclaim uses list-like scope for registered orphaned sidequests", async () => {
    const firstRepo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const secondRepo = new TestRepo({ seed: [["app.txt", "v1\n", "c2"]] });
    const sharedHome = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-reclaim-home-")));
    const elsewhere = nonRepoDir();
    try {
      type AssertionContract6 = { home: string };
(/* SAFETY: asserted as AssertionContract6. */ firstRepo as AssertionContract6).home = sharedHome;
      type AssertionContract7 = { home: string };
(/* SAFETY: asserted as AssertionContract7. */ secondRepo as AssertionContract7).home = sharedHome;

      ensureRepoIdentity(firstRepo.cwd);
      ensureRepoIdentity(secondRepo.cwd);
      await registerSidequestEntry(sharedHome, firstRepo, "repo-a-orphan", "orphaned");
      await registerSidequestEntry(sharedHome, secondRepo, "repo-b-orphan", "orphaned");
      await registerSidequestEntry(sharedHome, firstRepo, "active-entry", "active");

      const repoScoped = await firstRepo.runSd(["sidequest", "reclaim"]);
      assert.equal(repoScoped.status, 0, `repo-scoped reclaim failed: ${repoScoped.stderr || repoScoped.stdout}`);

      const afterRepoScoped = readGlobalSidequests(sharedHome).sidequests;
      assert.equal(afterRepoScoped["repo-a-orphan"], undefined, "repo-scoped reclaim removes this repo's orphan");
      assert.ok(afterRepoScoped["repo-b-orphan"], "repo-scoped reclaim leaves the second repo's orphan intact");
      assert.ok(afterRepoScoped["active-entry"], "repo-scoped reclaim leaves active entries intact");

      const globalScoped = await firstRepo.runSdIn(elsewhere, ["sidequest", "reclaim"]);
      assert.equal(globalScoped.status, 0, `global reclaim failed: ${globalScoped.stderr || globalScoped.stdout}`);

      const afterGlobalScoped = readGlobalSidequests(sharedHome).sidequests;
      assert.equal(afterGlobalScoped["repo-b-orphan"], undefined, "global reclaim removes the remaining orphan across repositories");
      assert.ok(afterGlobalScoped["active-entry"], "global reclaim leaves active entries intact");

      const namedReclaim = await firstRepo.runSd(["sidequest", "reclaim", "active-entry"]);
      assert.notEqual(namedReclaim.status, 0, "named non-orphan reclaims should be rejected");
      const namedReclaimError = `${namedReclaim.stderr || ""}${namedReclaim.stdout || ""}`;
      assert.ok(namedReclaimError.length > 0, "named non-orphan reclaims should report an explicit error");

      const afterNamedReclaim = readGlobalSidequests(sharedHome).sidequests;
      assert.ok(afterNamedReclaim["active-entry"], "named non-orphan reclaims leave the entry present");
    } finally {
      firstRepo.destroy();
      secondRepo.destroy();
      fs.rmSync(sharedHome, { recursive: true, force: true });
      fs.rmSync(elsewhere, { recursive: true, force: true });
    }
  });
});
