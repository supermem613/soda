import { strict as assert } from "node:assert";
import { fs, getHostFs, setHostFs, type HostFs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

import { worktreeName } from "../../src/git/head.js";
import { pendingPath, repoWorkspaceDir, findRepoRoot } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

interface DoctorRecord {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
  issueKind?: string;
  path?: string;
  fixStatus?: string;
  action?: string;
}

function doctorData(stdout: string): DoctorRecord[] {
  return (/* SAFETY: asserted as { data: DoctorRecord[] }. */ JSON.parse(stdout) as { data: DoctorRecord[] }).data;
}

function mkRoot(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), "sd-doctorfix-"));
}

function journalCommands(repo: TestRepo): string[] {
  const dir = path.join(repo.workspaceRepoDir(), "journal");
  let names: string[] = [];
  try {
    names = fs.readdirSync(dir).filter((n) => n.endsWith(".ndjson"));
  } catch {
    return [];
  }
  return names
    .flatMap((n) => fs.readFileSync(path.join(dir, n), "utf8").split(/\r?\n/))
    .filter(Boolean)
    .flatMap((line) => {
      try {
        const rec = /* SAFETY: asserted as { type?: string; command?: string }. */ JSON.parse(line) as { type?: string; command?: string };
        return rec.type === "begin" && rec.command ? [rec.command] : [];
      } catch {
        return [];
      }
    });
}

function findDoctorCheck(records: DoctorRecord[], matcher: (record: DoctorRecord) => boolean): DoctorRecord | undefined {
  return records.find(matcher);
}

function findStructuralCheck(records: DoctorRecord[], scope: "profile" | "repo"): DoctorRecord | undefined {
  const scopeTokens = scope === "profile" ? ["profile", "~/.sd", "home", "global"] : ["repo", ".sd", "workspace"];
  return findDoctorCheck(records, (record) => {
    const haystack = `${record.name} ${record.detail}`.toLowerCase();
    return scopeTokens.some((token) => haystack.includes(token.toLowerCase())) && /struct|layout|corrupt|broken/.test(haystack);
  });
}

function pendingStatePath(repo: TestRepo): string {
  const repoRoot = findRepoRoot(repo.cwd);
  const workspaceDir = repoWorkspaceDir(repoRoot);
  return pendingPath(workspaceDir, worktreeName(repoRoot));
}

describe("sd doctor health checks", () => {
  it("emits no records at all when every check is healthy", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");
      const read = await r.runSd(["doctor"]);
      assert.equal(read.status, 0, read.stdout);
      const data = doctorData(read.stdout);
      const undoHygiene = data.find((record) => record.name === "undo-hygiene");
      assert.equal(undoHygiene, undefined, "doctor emits no undo-hygiene record when there is nothing to reclaim");
      assert.equal(data.length, 0, `a fully healthy doctor emits an empty report, got ${read.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("flags an active sidequest whose worktree is not a valid git worktree without mutating the registry or filesystem", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const start = await r.runSd(["sidequest", "start", "broken-worktree"]);
      assert.equal(start.status, 0, "sidequest start");

      const registryPath = path.join(r.home, ".sd", "sidequests.json");
      const beforeRegistry = /* SAFETY: asserted as { sidequests: Record<string, { path: string; state: string }> }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as { sidequests: Record<string, { path: string; state: string }> };
      const entry = beforeRegistry.sidequests["broken-worktree"];
      assert.ok(entry, "sidequest start wrote a registry entry");

      const worktreePath = entry.path;
      fs.rmSync(path.join(worktreePath, ".git"), { recursive: true, force: true });

      const read = await r.runSd(["doctor"]);
      assert.equal(read.status, 1, "plain doctor should report the broken active sidequest");
      const record = findDoctorCheck(doctorData(read.stdout), (check) => {
        const haystack = `${check.name} ${check.detail}`.toLowerCase();
        return haystack.includes("worktree") && haystack.includes("active") && haystack.includes("sidequest");
      });
      assert.ok(record, "doctor includes a broken active-sidequest worktree check");
      assert.equal(record!.ok, false, "the broken worktree is reported as unhealthy");

      const afterRegistry = /* SAFETY: asserted as { sidequests: Record<string, { path: string; state: string }> }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as { sidequests: Record<string, { path: string; state: string }> };
      assert.deepEqual(afterRegistry, beforeRegistry, "plain doctor does not mutate the global sidequest registry");
      assert.ok(fs.existsSync(worktreePath), "plain doctor does not remove the sidequest worktree directory");
    } finally {
      r.destroy();
    }
  });

  it("ignores broken active sidequests that belong to a different repo", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      // Adopt the repo so the managed git interlock is healthy; a git-only repo
      // is deliberately flagged by plain `sd doctor` until `sd doctor fix`.
      assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");
      const registryPath = path.join(r.home, ".sd", "sidequests.json");
      const unrelatedRepo = path.join(r.home, "other-repo");
      const unrelatedWorktree = path.join(r.home, ".sd", "sidequests", "other-broken");
      fs.mkdirSync(path.join(unrelatedRepo, ".git"), { recursive: true });
      fs.mkdirSync(unrelatedWorktree, { recursive: true });
      fs.writeFileSync(path.join(unrelatedWorktree, "keep.txt"), "not this repo\n", "utf8");
      fs.writeFileSync(
        registryPath,
        JSON.stringify(
          {
            version: 2,
            sidequests: {
              "other-broken": {
                name: "other-broken",
                path: unrelatedWorktree,
                wtName: "other-broken",
                originWtName: "main",
                repoRoot: unrelatedRepo,
                stream: "other-broken",
                originStream: "main",
                originRef: "refs/heads/main",
                baseSha: "deadbeef",
                state: "active",
                createdAt: new Date(0).toISOString(),
              },
            },
          },
          null,
          2,
        ),
        "utf8",
      );

      const read = await r.runSd(["doctor"]);
      assert.equal(read.status, 0, read.stdout);
      const record = findDoctorCheck(doctorData(read.stdout), (check) => check.name === "sidequest-integrity");
      assert.equal(record, undefined, "doctor does not report unrelated repo sidequest integrity failures");

      const fix = await r.runSd(["doctor", "fix"]);
      assert.equal(fix.status, 0, fix.stdout);
      const afterRegistry = /* SAFETY: asserted as { sidequests: JsonObject }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as { sidequests: JsonObject };
      assert.ok(afterRegistry.sidequests["other-broken"], "doctor fix leaves unrelated repo sidequest bookkeeping untouched");
      assert.ok(fs.existsSync(unrelatedWorktree), "doctor fix leaves unrelated repo sidequest files untouched");
    } finally {
      r.destroy();
    }
  });

  it("reports structural problems in both the profile and repo .sd locations without fixing them", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      fs.mkdirSync(path.join(r.cwd, ".sd"), { recursive: true });
      const profileIssueDir = path.join(r.home, ".sd", "profile-structural-issue");
      const repoIssueDir = path.join(r.workspaceRepoDir(), "repo-structural-issue");
      fs.mkdirSync(profileIssueDir, { recursive: true });
      fs.writeFileSync(path.join(profileIssueDir, "note.txt"), "profile\n");
      fs.mkdirSync(repoIssueDir, { recursive: true });
      fs.writeFileSync(path.join(repoIssueDir, "note.txt"), "repo\n");

      const read = await r.runSd(["doctor"]);
      assert.equal(read.status, 1, "plain doctor should report structural issues");

      const profileCheck = findStructuralCheck(doctorData(read.stdout), "profile");
      assert.ok(profileCheck, "doctor includes a profile .sd structural check");
      assert.equal(profileCheck!.ok, false, "the profile .sd structural issue is reported as unhealthy");
      assert.ok(fs.existsSync(profileIssueDir), "plain doctor does not remove the profile structural issue");

      const repoCheck = findStructuralCheck(doctorData(read.stdout), "repo");
      assert.ok(repoCheck, "doctor includes a repo .sd structural check");
      assert.equal(repoCheck!.ok, false, "the repo .sd structural issue is reported as unhealthy");
      assert.ok(fs.existsSync(repoIssueDir), "plain doctor does not remove the repo structural issue");
    } finally {
      r.destroy();
    }
  });

  it("repairs structural issues and broken empty sidequest bookkeeping", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      fs.mkdirSync(path.join(r.cwd, ".sd"), { recursive: true });
      const profileSafeIssueDir = path.join(r.home, ".sd", "safe-profile-issue");
      const repoSafeIssueDir = path.join(r.workspaceRepoDir(), "safe-repo-issue");
      fs.mkdirSync(profileSafeIssueDir, { recursive: true });
      fs.mkdirSync(repoSafeIssueDir, { recursive: true });

      const profileUnsafeIssueDir = path.join(r.home, ".sd", "unsafe-profile-issue");
      const repoUnsafeIssueDir = path.join(r.workspaceRepoDir(), "unsafe-repo-issue");
      fs.mkdirSync(profileUnsafeIssueDir, { recursive: true });
      fs.writeFileSync(path.join(profileUnsafeIssueDir, "keep.txt"), "keep\n");
      fs.mkdirSync(repoUnsafeIssueDir, { recursive: true });
      fs.writeFileSync(path.join(repoUnsafeIssueDir, "keep.txt"), "keep\n");

      const registryPath = path.join(r.home, ".sd", "sidequests.json");
      fs.writeFileSync(
        registryPath,
        JSON.stringify(
          {
            version: 2,
            sidequests: {
              "empty-bookkeeping": {
                name: "empty-bookkeeping",
                path: path.join(r.home, ".sd", "sidequests", "empty-bookkeeping"),
                wtName: "empty-bookkeeping",
                originWtName: "main",
                repoRoot: r.cwd,
                stream: "empty-bookkeeping",
                originStream: "main",
                originRef: "refs/heads/main",
                baseSha: "deadbeef",
                state: "active",
                createdAt: new Date(0).toISOString(),
              },
            },
          },
          null,
          2,
        ),
        "utf8",
      );

      const fix = await r.runSd(["doctor", "fix"]);
      assert.equal(fix.status, 0, fix.stdout);
      assert.ok(!fs.existsSync(profileSafeIssueDir), "doctor fix removes the safe profile structural issue");
      assert.ok(!fs.existsSync(repoSafeIssueDir), "doctor fix removes the safe repo structural issue");
      assert.ok(!fs.existsSync(path.join(r.home, ".sd", "sidequests", "empty-bookkeeping")), "doctor fix removes empty sidequest bookkeeping");

      const registry = /* SAFETY: asserted as { sidequests: JsonObject }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as { sidequests: JsonObject };
      assert.equal(registry.sidequests["empty-bookkeeping"], undefined, "doctor fix removes broken empty sidequest bookkeeping");

      assert.ok(!fs.existsSync(profileUnsafeIssueDir), "doctor fix removes the profile structural issue with content");
      assert.ok(!fs.existsSync(repoUnsafeIssueDir), "doctor fix removes the repo structural issue with content");
    } finally {
      r.destroy();
    }
  });
});

it("flags settled registered atomic temp residue under doctor and removes it under fix", async () => {
  const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
  try {
    assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

    const residuePath = path.join(r.workspaceRepoDir(), "streams.json.tmp.12345.1700000000000");
    fs.mkdirSync(path.dirname(residuePath), { recursive: true });
    fs.writeFileSync(residuePath, "stale\n", "utf8");
    const stale = new Date(Date.now() - 60 * 60_000);
    fs.utimesSync(residuePath, stale, stale);

    const report = await r.runSd(["doctor"]);
    const reportRecord = doctorData(report.stdout).find((rec) => rec.issueKind === "registered-temp-residue" && rec.path === residuePath);
    assert.ok(reportRecord, "sd doctor flags settled registered atomic temp residue");
    assert.equal(reportRecord!.ok, false, "sd doctor flags settled residue as a problem");
    assert.ok(fs.existsSync(residuePath), "sd doctor reports residue without deleting it");

    const fix = await r.runSd(["doctor", "fix"]);
    assert.ok(!fs.existsSync(residuePath), "doctor fix removes registered atomic temp residue");

    const residueRecord = doctorData(fix.stdout).find((record) => record.issueKind === "registered-temp-residue" && record.path === residuePath);
    assert.ok(residueRecord, "doctor fix removes registered atomic temp residue");
    assert.equal(residueRecord!.fixStatus, "removed", "doctor fix removes registered atomic temp residue");
  } finally {
    r.destroy();
  }
});

it("treats a concurrent unlink race as convergence under doctor fix", async () => {
  const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
  const memFs = getHostFs();
  try {
    assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

    const residuePath = path.join(r.workspaceRepoDir(), "streams.json.tmp.12345.1700000000000");
    fs.mkdirSync(path.dirname(residuePath), { recursive: true });
    fs.writeFileSync(residuePath, "stale\n", "utf8");
    const stale = new Date(Date.now() - 60 * 60_000);
    fs.utimesSync(residuePath, stale, stale);

    let raced = false;
    const racingFs = /* SAFETY: asserted as HostFs. */ new Proxy(memFs, {
      get(target, prop, _receiver) {
        const value = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
        if (!isRuntimeFunction(value)) {
          return value;
        }
        return (...args: unknown[]) => {
          if (prop === "unlinkSync" && isRuntimeString(args[0]) && path.resolve(args[0]) === path.resolve(residuePath) && !raced) {
            raced = true;
            // A concurrent doctor wins the race and removes the file first, so
            // this process observes ENOENT on its own unlink of the same temp.
            Function.prototype.apply.call(target.unlinkSync, target, args);
            const err = /* SAFETY: asserted as NodeJS.ErrnoException. */ new Error("ENOENT: no such file or directory, unlink") as NodeJS.ErrnoException;
            err.code = "ENOENT";
            throw err;
          }
          return Function.prototype.apply.call(value, target, args);
        };
      },
    }) as HostFs;

    setHostFs(racingFs);
    const fix = await r.runSd(["doctor", "fix"]);
    setHostFs(memFs);

    assert.ok(raced, "the injected unlink race fired");
    assert.equal(fix.status, 0, `doctor fix converges green after a concurrent unlink race: ${fix.stdout}`);
    assert.ok(!fs.existsSync(residuePath), "the settled residue is gone after the race");
    const record = doctorData(fix.stdout).find((rec) => rec.issueKind === "registered-temp-residue" && rec.path === residuePath);
    assert.ok(record, "doctor fix reports the raced residue");
    assert.equal(record!.ok, true, "doctor fix reports the raced residue as converged, not failed");
    assert.equal(record!.fixStatus, "removed", "doctor fix reports the raced residue as removed");
  } finally {
    setHostFs(memFs);
    r.destroy();
  }
});

it("removes stale registered atomic temp residue across profile, journal, and worktree stores", async () => {
  const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
  try {
    assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

    const undoDir = path.join(r.workspaceRepoDir(), "journal", "undo");
    fs.mkdirSync(undoDir, { recursive: true });
    const worktreeDir = r.workspaceWorktreeDir();
    const homeSdDir = path.join(r.home, ".sd");

    const residuePaths = [
      path.join(homeSdDir, "sidequests.json.tmp.12345.1700000000000"),
      path.join(undoDir, "history.json.tmp.12345.1700000000000"),
      path.join(worktreeDir, "pending.json.tmp.12345.1700000000000"),
      path.join(worktreeDir, "scratch.idx.tmp.12345.1700000000000"),
    ];
    const staleMtime = new Date(Date.now() - 60 * 60_000);
    for (const residuePath of residuePaths) {
      fs.mkdirSync(path.dirname(residuePath), { recursive: true });
      fs.writeFileSync(residuePath, "stale\n", "utf8");
      fs.utimesSync(residuePath, staleMtime, staleMtime);
    }

    const fix = await r.runSd(["doctor", "fix"]);
    const records = doctorData(fix.stdout);
    for (const residuePath of residuePaths) {
      assert.ok(!fs.existsSync(residuePath), `doctor fix removes ${residuePath}`);
      const record = records.find(
        (rec) => rec.issueKind === "registered-temp-residue" && rec.path === residuePath,
      );
      assert.ok(record, `doctor fix reports pruning ${residuePath}`);
      assert.equal(record!.fixStatus, "removed", `doctor fix marks ${residuePath} removed`);
    }
  } finally {
    r.destroy();
  }
});

it("does not flag an in-grace atomic temp under either doctor or doctor fix", async () => {
  const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
  try {
    assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

    const freshPath = path.join(r.workspaceRepoDir(), "streams.json.tmp.777.1700000000000");
    fs.mkdirSync(path.dirname(freshPath), { recursive: true });
    fs.writeFileSync(freshPath, "in-flight\n", "utf8");
    const now = new Date();
    fs.utimesSync(freshPath, now, now);

    for (const args of [["doctor"], ["doctor", "fix"]]) {
      const run = await r.runSd(args);
      assert.equal(run.status, 0, `sd ${args.join(" ")} stays green for an in-flight atomic temp`);
      assert.equal(
        doctorData(run.stdout).find((rec) => rec.issueKind === "registered-temp-residue" && rec.path === freshPath),
        undefined,
        `sd ${args.join(" ")} does not report an in-flight atomic temp as residue`,
      );
      assert.ok(fs.existsSync(freshPath), `sd ${args.join(" ")} leaves an in-flight atomic temp in place`);
    }
  } finally {
    r.destroy();
  }
});

it("flags manual atomic temp residue identically under doctor and doctor fix without deleting it", async () => {
  const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
  try {
    assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

    const shelfResidue = path.join(r.workspaceRepoDir(), "shelves", "default.dpk.123.tmp");
    fs.mkdirSync(path.dirname(shelfResidue), { recursive: true });
    fs.writeFileSync(shelfResidue, "stale shelf\n", "utf8");
    const stale = new Date(Date.now() - 60 * 60_000);
    fs.utimesSync(shelfResidue, stale, stale);

    for (const args of [["doctor"], ["doctor", "fix"]]) {
      const run = await r.runSd(args);
      assert.notEqual(run.status, 0, `sd ${args.join(" ")} stays non-green while manual residue remains`);
      const record = doctorData(run.stdout).find(
        (rec) => rec.issueKind === "registered-temp-residue" && rec.path === shelfResidue,
      );
      assert.ok(record, `sd ${args.join(" ")} reports the manual residue`);
      assert.equal(record!.ok, false, `sd ${args.join(" ")} marks the manual residue as a problem`);
      assert.equal(record!.action, "manual action required", `sd ${args.join(" ")} marks the manual residue for manual action`);
      assert.ok(fs.existsSync(shelfResidue), `sd ${args.join(" ")} does not delete the manual residue`);
    }
  } finally {
    r.destroy();
  }
});

describe("sd doctor stale opened repair", () => {
  it("reports safe stale opened metadata without mutating it and repairs only the safe entries under fix", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const pendingFile = pendingStatePath(r);
      const unsafePath = path.join(r.cwd, "unsafe.txt");

      r.externalCommit("unsafe.txt", "tracked\n", "unsafe");
      fs.writeFileSync(unsafePath, "modified\n");

      const oldBlobId = "1111111111111111111111111111111111111111";
      const staleState = {
        version: 3,
        changelists: {
          default: {
            description: "<created by soda; use 'sd change' to add description>",
            files: [
              {
                workspacePath: path.join(r.cwd, "app.txt"),
                depotPath: "app.txt",
                action: "edit",
                haveRev: oldBlobId,
                type: "text",
                openedAt: new Date(0).toISOString(),
              },
              {
                workspacePath: unsafePath,
                depotPath: "unsafe.txt",
                action: "edit",
                haveRev: oldBlobId,
                type: "text",
                openedAt: new Date(0).toISOString(),
              },
            ],
            createdAt: new Date(0).toISOString(),
            updatedAt: new Date(0).toISOString(),
          },
        },
      };
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      fs.writeFileSync(pendingFile, `${JSON.stringify(staleState, null, 2)}\n`, "utf8");

      const before = JSON.parse(fs.readFileSync(pendingFile, "utf8"));

      const read = await r.runSd(["doctor"]);
      assert.equal(read.status, 1, "plain doctor should report safe stale opened metadata");
      const record = findDoctorCheck(doctorData(read.stdout), (check) => check.name === "stale-opened");
      assert.ok(record, "doctor includes a stale-opened check");
      assert.equal(record!.ok, false, "the safe stale opened record is reported as unhealthy");
      assert.deepEqual(JSON.parse(fs.readFileSync(pendingFile, "utf8")), before, "plain doctor does not mutate pending metadata");

      const fix = await r.runSd(["doctor", "fix"]);
      assert.equal(fix.status, 0, "doctor fix should repair safe stale opened metadata without failing");
      const fixedRecord = findDoctorCheck(doctorData(fix.stdout), (check) => check.name === "stale-opened");
      assert.ok(fixedRecord, "doctor fix includes a stale-opened check");
      assert.equal(fixedRecord!.ok, true, "after fix the stale-opened check is resolved");
      const after = /* SAFETY: asserted as typeof staleState. */ JSON.parse(fs.readFileSync(pendingFile, "utf8")) as typeof staleState;
      assert.equal(after.changelists.default.files.length, 1, "doctor fix removes the safe stale opened record");
      assert.equal(after.changelists.default.files[0].workspacePath, unsafePath, "doctor fix leaves the unsafe stale opened record in place");
    } finally {
      r.destroy();
    }
  });
});

describe("sd doctor fix sidequest root reclaim", () => {
  it("flags a stray sidequest-root dir on read, then reclaims it under fix", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      assert.equal((await r.runSd(["config", "set", "sidequest.root", root])).status, 0, "config set sidequest.root");

      // A directory under the root not backed by any live sidequest: a husk a
      // crashed or pinned finish left behind.
      const stray = path.join(root, "strayquest");
      fs.mkdirSync(stray, { recursive: true });
      fs.writeFileSync(path.join(stray, "leftover.txt"), "junk\n");

      // Read path: report it but never mutate, and never record to the journal.
      const read = await r.runSd(["doctor"]);
      const sidequestCheck = doctorData(read.stdout).find((d) => d.name === "sidequest-root");
      assert.ok(sidequestCheck, "doctor includes a sidequest-root check");
      assert.equal(sidequestCheck!.ok, false, "the stray dir is reported as reclaimable");
      assert.ok(fs.existsSync(stray), "plain doctor does not remove the stray dir");
      assert.equal(journalCommands(r).includes("doctor"), false, "plain doctor stays journal-exempt");

      // Fix path: reclaim the stray dir without snapshotting recovery state.
      const fix = await r.runSd(["doctor", "fix"]);
      const fixedCheck = doctorData(fix.stdout).find((d) => d.name === "sidequest-root");
      assert.ok(fixedCheck, "doctor fix includes a sidequest-root check");
      assert.equal(fixedCheck!.ok, true, "after fix the root is clean");
      assert.ok(!fs.existsSync(stray), "doctor fix removed the stray dir");
      assert.equal(journalCommands(r).includes("doctor"), false, "doctor fix stays journal-exempt");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});

describe("sd doctor sidecar-opened repair", () => {
  it("reports soda-owned pending records without mutating them and removes only those records under fix", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await r.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

      const pendingFile = pendingStatePath(r);
      const userPath = path.join(r.cwd, "app.txt");
      const sidecarPath = path.join(r.cwd, ".sd", "captured.txt");
      fs.writeFileSync(sidecarPath, "sidecar bytes\n", "utf8");

      const seeded = {
        version: 3,
        changelists: {
          default: {
            description: "<created by soda; use 'sd change' to add description>",
            files: [
              {
                workspacePath: userPath,
                depotPath: "app.txt",
                action: "edit",
                haveRev: "head",
                type: "text",
                openedAt: new Date(0).toISOString(),
              },
              {
                workspacePath: sidecarPath,
                depotPath: ".sd/captured.txt",
                action: "add",
                haveRev: "0",
                type: "text",
                openedAt: new Date(0).toISOString(),
              },
            ],
            createdAt: new Date(0).toISOString(),
            updatedAt: new Date(0).toISOString(),
          },
        },
      };
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      fs.writeFileSync(pendingFile, `${JSON.stringify(seeded, null, 2)}\n`, "utf8");
      const before = fs.readFileSync(pendingFile, "utf8");

      const read = await r.runSd(["doctor"]);
      assert.equal(read.status, 1, "plain doctor should report soda-owned pending records");
      const record = findDoctorCheck(doctorData(read.stdout), (check) => check.name === "sidecar-opened");
      assert.ok(record, "doctor includes a sidecar-opened check");
      assert.equal(record!.ok, false, "the soda-owned pending record is reported as unhealthy");
      assert.equal(record!.issueKind, "sidecar-opened", "an issue record names sidecar-opened");
      assert.match(record!.detail, /1 /, "read-only report counts exactly one soda-owned pending record");
      assert.equal(fs.readFileSync(pendingFile, "utf8"), before, "plain doctor does not mutate pending metadata");
      assert.ok(fs.existsSync(sidecarPath), "plain doctor does not delete soda workspace files");

      const fix = await r.runSd(["doctor", "fix"]);
      assert.equal(fix.status, 0, "doctor fix should repair soda-owned pending records without failing");
      const fixedRecord = findDoctorCheck(doctorData(fix.stdout), (check) => check.name === "sidecar-opened");
      assert.ok(fixedRecord, "doctor fix includes a sidecar-opened check");
      assert.equal(fixedRecord!.ok, true, "after fix the sidecar-opened check is resolved");
      assert.match(fixedRecord!.detail, /1 /, "fix reports the removed soda-owned pending count");
      assert.ok(fs.existsSync(sidecarPath), "doctor fix does not delete soda workspace files");

      const after = /* SAFETY: asserted as typeof seeded. */ JSON.parse(fs.readFileSync(pendingFile, "utf8")) as typeof seeded;
      assert.equal(after.changelists.default.files.length, 1, "doctor fix leaves exactly the ordinary user pending record");
      assert.equal(after.changelists.default.files[0].workspacePath, userPath, "the remaining pending record is the ordinary user file");
    } finally {
      r.destroy();
    }
  });
});
