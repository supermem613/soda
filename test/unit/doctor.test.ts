import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { getHostFs, setHostFs, type HostFs } from "../../src/platform/hostFs.js";
import { pendingPath, repoWorkspaceDir } from "../../src/workspace/paths.js";
import { ensureRepoIdentity } from "../../src/workspace/repoIdentity.js";
import { testGitBackend } from "../support/testBackend.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeFunction } from "../../src/domain/runtime-type.js";

function createDoctorFixture() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-doctor-unit-"));
  const repo = path.join(dir, "repo");
  const home = path.join(dir, "home");
  fs.mkdirSync(repo, { recursive: true });
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(repo, ".git"), { recursive: true });
  return { dir, repo, home };
}

/**
 * DIRC v2 bytes from the git index format, not soda serializeEntries.
 * Git pads each entry so (62 + path + NUL) is a multiple of 8.
 * omitPad: true reproduces the live soda checkout: path length ≡ 2 mod 8
 * and 0 pad bytes after NUL, so the next entry is misaligned.
 */
function writeDircV2(
  indexPath: string,
  entries: ReadonlyArray<{ path: string; omitPad: boolean }>,
): void {
  const chunks: Buffer[] = [];
  for (const entry of entries) {
    const pathBytes = Buffer.from(entry.path, "utf8");
    const fixed = Buffer.alloc(62);
    fixed.writeUInt32BE(0o100644, 24);
    Buffer.alloc(20, 0x11).copy(fixed, 40);
    fixed.writeUInt16BE(pathBytes.length, 60);
    let body = Buffer.concat([fixed, pathBytes, Buffer.from([0])]);
    if (!entry.omitPad) {
      const pad = (8 - (body.length % 8)) % 8;
      if (pad > 0) {
        body = Buffer.concat([body, Buffer.alloc(pad)]);
      }
    }
    chunks.push(body);
  }
  const header = Buffer.alloc(12);
  header.write("DIRC", 0, 4, "ascii");
  header.writeUInt32BE(2, 4);
  header.writeUInt32BE(entries.length, 8);
  const withoutChecksum = Buffer.concat([header, ...chunks]);
  const checksum = crypto.createHash("sha1").update(withoutChecksum).digest();
  fs.writeFileSync(indexPath, Buffer.concat([withoutChecksum, checksum]));
}

function createHost(home: string) {
  let stdout = "";
  let exitCodeValue = 0;
  return {
    host: {
      out: (text: string) => {
        stdout += text;
      },
      err: () => {},
      setExitCode: (code: number) => {
        exitCodeValue = code;
      },
      exit: (code: number) => {
        throw new Error(`unexpected exit ${code}`);
      },
      exitCode: () => exitCodeValue,
      homeDir: () => home,
    },
    readJson: () => /* SAFETY: asserted as { ok: boolean; data: JsonObject[] }. */ JSON.parse(stdout) as { ok: boolean; data: JsonObject[] },
    exitCode: () => exitCodeValue,
  };
}

async function withDoctorRunner<T>(fn: () => Promise<T>): Promise<T> {
  return fn();
}

// Smoke test: doctor module loads and runChecks-style shape is intact.
// Real environment checks belong in test/component/.
describe("doctor", () => {

  it("workspace-fs-parity reports missing exclude and doctor fix restores it", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const { dir, repo, home } = createDoctorFixture();
    // Doctor check uses real host FS + Windows attrib by default. Unit scope only
    // needs exclude restore; Hidden is covered in fsParity.test with injected deps.
    // A non-identity hostFs backend keeps disk I/O but skips isRealHostFs attrib work.
    const realHostFs = getHostFs();
    const unitHostFs = /* SAFETY: asserted as HostFs. */ new Proxy(realHostFs, {
      get(target, prop, _recv) {
        const value = target[/* SAFETY: asserted as keyof HostFs. */ prop as keyof HostFs];
        return isRuntimeFunction(value) ? Function.prototype.bind.call(value, target) : value;
      },
    }) as HostFs;
    setHostFs(unitHostFs);
    try {
      fs.mkdirSync(path.join(repo, ".sd"), { recursive: true });
      fs.writeFileSync(path.join(repo, ".sd", "repo-id"), "00000000-0000-4000-8000-000000000001\n", "utf8");
      const host = {
        out: () => {},
        err: () => {},
        setExitCode: () => {},
        exit: (code: number) => {
          throw new Error(`unexpected exit ${code}`);
        },
        exitCode: () => 0,
        homeDir: () => home,
      };
      const before = await runChecks({ workingDir: repo, host }, false, undefined, ["workspace-fs-parity"]);
      const bad = before.find((c) => c.name === "workspace-fs-parity");
      assert.ok(bad, "workspace-fs-parity check is present");
      assert.equal(bad!.ok, false, "missing exclude must fail the check");

      const after = await runChecks({ workingDir: repo, host }, true, undefined, ["workspace-fs-parity"]);
      const fixed = after.find((c) => c.name === "workspace-fs-parity");
      assert.ok(fixed);
      assert.equal(fixed!.ok, true, "fix restores exclude");
      const exclude = fs.readFileSync(path.join(repo, ".git", "info", "exclude"), "utf8");
      assert.match(exclude, /^\/\.sd\/$/m);
    } finally {
      setHostFs(realHostFs);
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
  it("the node check passes on a supported Node (>=22, matching package.json engines)", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-doctor-unit-"));
    try {
      const node = (await runChecks({
        workingDir: dir,
        host: {
          out: () => {},
          err: () => {},
          setExitCode: () => {},
          exit: (code) => {
            throw new Error(`unexpected exit ${code}`);
          },
          exitCode: () => 0,
          homeDir: () => dir,
        },
      }, false, undefined, ["node"])).find((c) => c.name === "node");
      assert.ok(node, "node check present");
      assert.equal(node!.ok, true, `node check must pass on the running supported Node ${process.versions.node}`);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("review-sessions doctor fix reclaims dead sessions and keeps live ones", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const {
      createReviewSession,
      updateReviewSessionRuntime,
      reviewSessionDir,
    } = await import("../../src/review/sessionStore.js");
    const { dir, repo, home } = createDoctorFixture();
    try {
      const workspaceDir = path.join(repo, ".sd");
      fs.mkdirSync(workspaceDir, { recursive: true });
      fs.writeFileSync(path.join(workspaceDir, "repo-id"), "00000000-0000-4000-8000-000000000099\n", "utf8");
      fs.writeFileSync(path.join(workspaceDir, "meta.json"), `${JSON.stringify({ version: 1 })}\n`, "utf8");

      createReviewSession({
        workspaceDir,
        repoRoot: repo,
        sessionId: "dead-sess",
        surface: "vdiff",
        cwd: repo,
      });
      updateReviewSessionRuntime({
        workspaceDir,
        sessionId: "dead-sess",
        runtime: {
          kind: "vdiff-worker",
          pid: 999_777,
          startedAt: "2026-08-14T04:00:00.000Z",
          heartbeatAt: "2026-08-14T04:00:00.000Z",
        },
      });
      createReviewSession({
        workspaceDir,
        repoRoot: repo,
        sessionId: "live-sess",
        surface: "tdiff",
        cwd: repo,
      });
      updateReviewSessionRuntime({
        workspaceDir,
        sessionId: "live-sess",
        runtime: {
          kind: "tdiff-process",
          pid: process.pid,
          startedAt: "2026-08-14T04:00:00.000Z",
          heartbeatAt: "2026-08-14T04:00:00.000Z",
        },
      });

      const host = {
        out: () => {},
        err: () => {},
        setExitCode: () => {},
        exit: (code: number) => {
          throw new Error(`unexpected exit ${code}`);
        },
        exitCode: () => 0,
        homeDir: () => home,
      };
      const before = await runChecks({ workingDir: repo, host }, false, undefined, ["review-sessions"]);
      const bad = before.find((c) => c.name === "review-sessions");
      assert.ok(bad);
      assert.equal(bad!.ok, false);

      const after = await runChecks({ workingDir: repo, host }, true, undefined, ["review-sessions"]);
      const fixed = after.find((c) => c.name === "review-sessions");
      assert.ok(fixed);
      assert.equal(fixed!.ok, true);
      assert.equal(fs.existsSync(reviewSessionDir(workspaceDir, "dead-sess")), false);
      assert.equal(fs.existsSync(reviewSessionDir(workspaceDir, "live-sess")), true);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("emits one actionable JSON record per .sd structure issue", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const legacyPath = path.join(repo, ".sd", "blackbox");
        fs.mkdirSync(legacyPath, { recursive: true });
        fs.writeFileSync(path.join(legacyPath, "legacy.txt"), "legacy", "utf8");

        const strayPath = path.join(home, ".sd", "stray");
        fs.mkdirSync(strayPath, { recursive: true });
        fs.writeFileSync(path.join(strayPath, "note.txt"), "keep me", "utf8");
        const profileVdiffPath = path.join(home, ".sd", "vdiff");
        const repoVdiffPath = path.join(repo, ".sd", "vdiff");
        fs.mkdirSync(path.join(profileVdiffPath, "browser-profile"), { recursive: true });
        fs.mkdirSync(repoVdiffPath, { recursive: true });

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: false, only: ["repo-sd-structure", "profile-sd-structure"] }, { workingDir: repo, host: capture.host });
        const out = capture.readJson();
        assert.equal(out.ok, true);
        assert.equal(capture.exitCode(), 1);

        assert.equal(out.data.some((record) => record.name === "node"), false);
        const repoIssue = out.data.find((record) => record.name === "repo-sd-structure" && record.path === legacyPath);
        const profileIssue = out.data.find((record) => record.name === "profile-sd-structure" && record.path === strayPath);
        const profileVdiffIssue = out.data.find((record) => record.name === "profile-sd-structure" && record.path === profileVdiffPath);
        const repoVdiffIssue = out.data.find((record) => record.name === "repo-sd-structure" && record.path === repoVdiffPath);
        assert.ok(repoIssue, "repo .sd issue record present");
        assert.ok(profileIssue, "profile .sd issue record present");
        assert.equal(profileVdiffIssue, undefined, "profile vdiff state is canonical");
        assert.equal(repoVdiffIssue, undefined, "workspace vdiff state is canonical");
        assert.equal(repoIssue!.recordType, "issue");
        assert.equal(repoIssue!.ok, false);
        assert.match(String(repoIssue!.detail), /(legacy|content|contains)/i);
        assert.equal(repoIssue!.action, "run sd doctor fix");
        assert.equal(profileIssue!.recordType, "issue");
        assert.equal(profileIssue!.ok, false);
        assert.match(String(profileIssue!.detail), /(noncanonical|content|contains)/i);
        assert.equal(profileIssue!.action, "run sd doctor fix");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("emits one JSON result per .sd structure issue during fix", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const legacyPath = path.join(repo, ".sd", "blackbox");
        fs.mkdirSync(legacyPath, { recursive: true });
        fs.writeFileSync(path.join(legacyPath, "legacy.txt"), "legacy", "utf8");

        const strayPath = path.join(home, ".sd", "stray");
        fs.mkdirSync(strayPath, { recursive: true });
        fs.writeFileSync(path.join(strayPath, "note.txt"), "keep me", "utf8");
        const profileVdiffPath = path.join(home, ".sd", "vdiff");
        const repoVdiffPath = path.join(repo, ".sd", "vdiff");
        fs.mkdirSync(path.join(profileVdiffPath, "browser-profile"), { recursive: true });
        fs.mkdirSync(repoVdiffPath, { recursive: true });

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: true, only: ["repo-sd-structure", "profile-sd-structure"] }, { workingDir: repo, host: capture.host });
        const out = capture.readJson();
        assert.equal(out.ok, true);

        assert.equal(fs.existsSync(legacyPath), false);
        assert.equal(fs.existsSync(strayPath), false);
        assert.equal(fs.existsSync(profileVdiffPath), true);
        assert.equal(fs.existsSync(repoVdiffPath), true);

        assert.equal(out.data.some((record) => record.name === "node"), false);
        const repoIssue = out.data.find((record) => record.name === "repo-sd-structure" && record.path === legacyPath);
        const profileIssue = out.data.find((record) => record.name === "profile-sd-structure" && record.path === strayPath);
        assert.ok(repoIssue, "repo .sd issue result present");
        assert.ok(profileIssue, "profile .sd issue result present");
        assert.equal(repoIssue!.recordType, "issue");
        assert.equal(repoIssue!.ok, true);
        assert.equal(repoIssue!.fixStatus, "removed");
        assert.equal(repoIssue!.action, "removed");
        assert.equal(profileIssue!.recordType, "issue");
        assert.equal(profileIssue!.ok, true);
        assert.equal(profileIssue!.fixStatus, "removed");
        assert.equal(profileIssue!.action, "removed");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("reports only THIS repo's reclaimable sidequest husks, never another repo's", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const root = path.join(home, ".sd", "sidequests");
        const ownHusk = path.join(root, "own-husk");
        const otherHusk = path.join(root, "other-husk");
        fs.mkdirSync(ownHusk, { recursive: true });
        fs.mkdirSync(otherHusk, { recursive: true });
        const otherRepo = path.join(dir, "other-repo");
        fs.mkdirSync(path.join(otherRepo, ".git"), { recursive: true });

        const entry = (name: string, husk: string, ownerRepo: string) => ({
          name,
          path: husk,
          wtName: name,
          originWtName: "main",
          repoRoot: ownerRepo,
          stream: name,
          originStream: "default",
          originRef: "refs/heads/main",
          baseSha: "0".repeat(40),
          state: "orphaned",
          createdAt: new Date(0).toISOString(),
          mergedCommit: "a".repeat(40),
        });
        fs.writeFileSync(
          path.join(home, ".sd", "sidequests.json"),
          JSON.stringify({
            version: 2,
            sidequests: {
              "own-husk": entry("own-husk", ownHusk, repo),
              "other-husk": entry("other-husk", otherHusk, otherRepo),
            },
          }),
          "utf8",
        );

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: false, only: ["sidequest-root"] }, { workingDir: repo, host: capture.host });
        const out = capture.readJson();

        const ownIssue = out.data.find((record) => record.name === "sidequest-root" && record.path === ownHusk);
        assert.ok(ownIssue, "this repo's orphaned husk is reported as reclaimable");
        assert.equal(ownIssue!.recordType, "issue");
        assert.equal(ownIssue!.ok, false);
        assert.equal(ownIssue!.issueKind, "reclaimable-directory");

        const otherIssue = out.data.find((record) => record.name === "sidequest-root" && record.path === otherHusk);
        assert.equal(otherIssue, undefined, "another repo's husk must never be reported when running here");
        assert.equal(capture.exitCode(), 1);
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("reclaims only THIS repo's husk during fix and leaves another repo's intact", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const root = path.join(home, ".sd", "sidequests");
        const ownHusk = path.join(root, "own-husk");
        const otherHusk = path.join(root, "other-husk");
        fs.mkdirSync(ownHusk, { recursive: true });
        fs.mkdirSync(otherHusk, { recursive: true });
        const otherRepo = path.join(dir, "other-repo");
        fs.mkdirSync(path.join(otherRepo, ".git"), { recursive: true });

        const entry = (name: string, husk: string, ownerRepo: string) => ({
          name,
          path: husk,
          wtName: name,
          originWtName: "main",
          repoRoot: ownerRepo,
          stream: name,
          originStream: "default",
          originRef: "refs/heads/main",
          baseSha: "0".repeat(40),
          state: "orphaned",
          createdAt: new Date(0).toISOString(),
          mergedCommit: "a".repeat(40),
        });
        fs.writeFileSync(
          path.join(home, ".sd", "sidequests.json"),
          JSON.stringify({
            version: 2,
            sidequests: {
              "own-husk": entry("own-husk", ownHusk, repo),
              "other-husk": entry("other-husk", otherHusk, otherRepo),
            },
          }),
          "utf8",
        );

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: true, only: ["sidequest-root"] }, { workingDir: repo, host: capture.host });

        assert.equal(fs.existsSync(ownHusk), false, "this repo's husk is reclaimed");
        assert.equal(fs.existsSync(otherHusk), true, "another repo's husk is left intact");

        const registry = /* SAFETY: asserted as { sidequests: JsonObject; }. */ JSON.parse(fs.readFileSync(path.join(home, ".sd", "sidequests.json"), "utf8")) as {
          sidequests: JsonObject;
        };
        assert.equal(registry.sidequests["own-husk"], undefined, "reclaimed husk's registry entry is dropped");
        assert.ok(registry.sidequests["other-husk"], "another repo's registry entry is preserved");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("surfaces corrupt sidequest recovery details inline instead of punting to other commands", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const ghostPath = path.join(home, ".sd", "sidequests", "ghost");
        fs.mkdirSync(path.join(home, ".sd", "sidequests"), { recursive: true });
        const identity = ensureRepoIdentity(repo);
        testGitBackend.run(["init"], { cwd: repo });
        fs.writeFileSync(path.join(repo, "seed.txt"), "seed\n", "utf8");
        testGitBackend.run(["add", "seed.txt"], { cwd: repo });
        testGitBackend.run(["commit", "-qm", "seed"], { cwd: repo });
        const streamTip = testGitBackend.run(["rev-parse", "HEAD"], { cwd: repo }).stdout.toString("utf8").trim();
        testGitBackend.run(["update-ref", "refs/sd/streams/ghost", streamTip], { cwd: repo });
        fs.writeFileSync(
          path.join(home, ".sd", "sidequests.json"),
          JSON.stringify({
            version: 2,
            sidequests: {
              ghost: {
                name: "ghost",
                path: ghostPath,
                wtName: "ghost",
                originWtName: "main",
                repoRoot: repo,
                repoIdentity: identity,
                stream: "ghost",
                originStream: "default",
                originRef: "refs/heads/main",
                baseSha: "0".repeat(40),
                state: "active",
                createdAt: new Date(0).toISOString(),
              },
            },
          }),
          "utf8",
        );

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: false, only: ["semantic-recovery"] }, { workingDir: repo, host: capture.host });
        const out = capture.readJson();

        const record = out.data.find((r) => r.name === "semantic-recovery" && r.path === ghostPath);
        assert.ok(record, "corrupt sidequest is reported inline as a semantic-recovery record");
        assert.equal(record!.ok, false);
        assert.equal(record!.issueKind, "missing-worktree");
        assert.match(String(record!.action), /sd sidequest recover ghost/);
        assert.doesNotMatch(String(record!.action ?? ""), /sd recovery scan/);
        assert.equal(capture.exitCode(), 1);
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });


  it("detects a missing repo identity and initializes it with fix", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        // A soda workspace that predates the identity schema: `.sd` exists but
        // carries no repo-id.
        fs.mkdirSync(path.join(repo, ".sd"), { recursive: true });
        const idFile = path.join(repo, ".sd", "repo-id");
        const { runChecks } = await import("../../src/commands/doctor.js");
        const globals = /* SAFETY: asserted as Parameters<typeof runChecks>[0]. */ { workingDir: repo, host: createHost(home).host } as Parameters<typeof runChecks>[0];

        const before = await runChecks(globals, false, undefined, ["repo-identity"]);
        const beforeCheck = before.find((c) => c.name === "repo-identity");
        assert.ok(beforeCheck, "a repo-identity check is reported");
        assert.equal(beforeCheck!.ok, false, "a missing repo identity is detected");
        assert.ok(!fs.existsSync(idFile), "repo-id is not created without fix");

        const after = await runChecks(globals, true, undefined, ["repo-identity"]);
        const afterCheck = after.find((c) => c.name === "repo-identity");
        assert.ok(afterCheck, "a repo-identity check is reported after fix");
        assert.equal(afterCheck!.ok, true, "fix initializes the repo identity");
        assert.ok(fs.existsSync(idFile), "repo-id file is created by fix");
        assert.match(fs.readFileSync(idFile, "utf8").trim(), /^[0-9a-f-]{36}$/, "repo-id is a uuid");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });


  it("repairs structural issues without taking undo snapshots of the broken tree", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const workspaceDir = path.join(repo, ".sd");
        const legacyPath = path.join(workspaceDir, "blackbox");
        fs.mkdirSync(legacyPath, { recursive: true });
        fs.writeFileSync(path.join(legacyPath, "legacy.txt"), "legacy", "utf8");

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: true, only: ["repo-sd-structure"] }, { workingDir: repo, host: capture.host });

        assert.equal(fs.existsSync(legacyPath), false);
        assert.equal(fs.existsSync(path.join(workspaceDir, "journal", "undo", "snapshots")), false);
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("backfills a missing repoIdentity on an active sidequest so it resolves again", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        // The repo has a minted identity, but a sidequest entry written before
        // the repoIdentity field existed carries only the repoRoot backlink. Such
        // an entry is invisible to identity-scoped `sd sidequest` resolution until
        // it is backfilled.
        const identity = ensureRepoIdentity(repo);
        const sqPath = path.join(home, ".sd", "sidequests", "legacy-sq");
        fs.mkdirSync(sqPath, { recursive: true });
        // Give the husk content and a .git so integrity repair retains it (does
        // not delete it as empty bookkeeping) and this test isolates the
        // identity backfill.
        fs.mkdirSync(path.join(sqPath, ".git"), { recursive: true });
        fs.writeFileSync(path.join(sqPath, "keep.txt"), "keep\n", "utf8");
        const registryPath = path.join(home, ".sd", "sidequests.json");
        fs.mkdirSync(path.dirname(registryPath), { recursive: true });
        fs.writeFileSync(
          registryPath,
          JSON.stringify({
            version: 2,
            sidequests: {
              "legacy-sq": {
                name: "legacy-sq",
                path: sqPath,
                wtName: "legacy-sq",
                originWtName: "main",
                repoRoot: repo,
                stream: "legacy-sq",
                originStream: "default",
                originRef: "refs/heads/main",
                baseSha: "0".repeat(40),
                state: "active",
                createdAt: new Date(0).toISOString(),
              },
            },
          }),
          "utf8",
        );

        const { runChecks } = await import("../../src/commands/doctor.js");
        const globals = /* SAFETY: asserted as Parameters<typeof runChecks>[0]. */ { workingDir: repo, host: createHost(home).host } as Parameters<typeof runChecks>[0];

        const before = await runChecks(globals, false, undefined, ["sidequest-identity"]);
        const beforeCheck = before.find((c) => c.name === "sidequest-identity");
        assert.ok(beforeCheck, "a sidequest-identity check is reported");
        assert.equal(beforeCheck!.ok, false, "an active sidequest missing its repo identity is detected");

        const after = await runChecks(globals, true, undefined, ["sidequest-identity"]);
        const afterCheck = after.find((c) => c.name === "sidequest-identity");
        assert.ok(afterCheck, "a sidequest-identity check is reported after fix");
        assert.equal(afterCheck!.ok, true, "fix backfills the missing repo identity");

        const registry = /* SAFETY: asserted as { sidequests: Record<string, { repoIdentity?: string }>; }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as {
          sidequests: Record<string, { repoIdentity?: string }>;
        };
        assert.equal(
          registry.sidequests["legacy-sq"].repoIdentity,
          String(identity),
          "the backfilled identity equals the identity computed from the entry's repoRoot",
        );
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("keeps the .sd/perf and .sd/dev directories as canonical soda workspace state", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const perfDir = path.join(repo, ".sd", "perf");
        const devDir = path.join(repo, ".sd", "dev");
        fs.mkdirSync(perfDir, { recursive: true });
        fs.mkdirSync(devDir, { recursive: true });
        fs.writeFileSync(path.join(perfDir, "2026-01-01T00-00-00-000Z-status-x.json"), "{}", "utf8");
        fs.writeFileSync(path.join(devDir, "perf.json"), JSON.stringify({ enabled: true }), "utf8");

        const { runChecks } = await import("../../src/commands/doctor.js");
        const globals = /* SAFETY: asserted as Parameters<typeof runChecks>[0]. */ { workingDir: repo, host: createHost(home).host } as Parameters<typeof runChecks>[0];

        const before = await runChecks(globals, false, undefined, ["repo-sd-structure"]);
        const structure = before.find((c) => c.name === "repo-sd-structure");
        assert.ok(structure, "a repo-sd-structure check is reported");
        assert.equal(structure!.ok, true, "perf and dev are canonical, so the repo .sd layout is healthy");

        await runChecks(globals, true, undefined, ["repo-sd-structure"]);
        assert.equal(fs.existsSync(perfDir), true, "fix preserves the perf report directory");
        assert.equal(fs.existsSync(devDir), true, "fix preserves the dev toggle directory");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("reports perf reports beyond the retention window as prunable", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const perfDir = path.join(repo, ".sd", "perf");
        fs.mkdirSync(perfDir, { recursive: true });
        for (let i = 1; i <= 25; i += 1) {
          fs.writeFileSync(path.join(perfDir, `report-${String(i).padStart(4, "0")}.json`), "{}", "utf8");
        }

        const { runChecks } = await import("../../src/commands/doctor.js");
        const globals = /* SAFETY: asserted as Parameters<typeof runChecks>[0]. */ { workingDir: repo, host: createHost(home).host } as Parameters<typeof runChecks>[0];

        const before = await runChecks(globals, false, undefined, ["perf-reports"]);
        const check = before.find((c) => c.name === "perf-reports");
        assert.ok(check, "a perf-reports check is reported");
        assert.equal(check!.ok, false, "25 reports exceed the retention window of 20");
        assert.match(String(check!.detail), /prun|exceed|retention/i);
        const record = (check!.records ?? []).find((r) => r.path === perfDir);
        assert.ok(record, "an actionable record points at the perf directory");
        assert.equal(record!.recordType, "issue");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("prunes perf reports to the newest retention window with fix", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withDoctorRunner(async () => {
      try {
        const perfDir = path.join(repo, ".sd", "perf");
        fs.mkdirSync(perfDir, { recursive: true });
        for (let i = 1; i <= 25; i += 1) {
          fs.writeFileSync(path.join(perfDir, `report-${String(i).padStart(4, "0")}.json`), "{}", "utf8");
        }

        const { runChecks } = await import("../../src/commands/doctor.js");
        const globals = /* SAFETY: asserted as Parameters<typeof runChecks>[0]. */ { workingDir: repo, host: createHost(home).host } as Parameters<typeof runChecks>[0];

        const after = await runChecks(globals, true, undefined, ["perf-reports"]);
        const check = after.find((c) => c.name === "perf-reports");
        assert.ok(check, "a perf-reports check is reported after fix");
        assert.equal(check!.ok, true, "fix prunes down to within the retention window");

        const remaining = fs.readdirSync(perfDir).filter((n) => n.endsWith(".json")).sort();
        assert.equal(remaining.length, 20, "exactly the newest 20 reports remain");
        assert.equal(remaining[0], "report-0006.json", "the oldest kept report is the 6th oldest");
        assert.equal(remaining[19], "report-0025.json", "the newest report is retained");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("git-index reports an unreadable DIRC when a path of length 2 mod 8 has no pad", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const { dir, repo, home } = createDoctorFixture();
    try {
      // 26 ≡ 2 (mod 8). Git wants 7 pad bytes after path+NUL; this fixture writes 0.
      const firstPath = "abcdefghijklmnopqrstuvwxyz";
      const secondPath = ".claude/skills/sd/SKILL.md";
      assert.equal(firstPath.length % 8, 2);
      writeDircV2(path.join(repo, ".git", "index"), [
        { path: firstPath, omitPad: true },
        { path: secondPath, omitPad: false },
      ]);
      const host = createHost(home).host;
      const checks = await runChecks({ workingDir: repo, host }, false, undefined, ["git-index"]);
      const gitIndex = checks.find((check) => check.name === "git-index");
      assert.ok(gitIndex, "doctor exposes a git-index check");
      assert.equal(gitIndex.ok, false);
      assert.match(gitIndex.detail, /unreadable|DIRC|index/i);
      assert.match(gitIndex.hint ?? "", /sd doctor fix/);
      const record = (gitIndex.records ?? []).find((row) => row.issueKind === "git-index-unreadable");
      assert.ok(record, "an issue record names git-index-unreadable");
      assert.equal(record.ok, false);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("ignored-opened drops auto-opened ignored paths on fix and keeps the rest", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const { dir, repo, home } = createDoctorFixture();
    try {
      fs.mkdirSync(path.join(repo, ".git", "info"), { recursive: true });
      fs.writeFileSync(path.join(repo, ".gitignore"), "node_modules/\n", "utf8");
      fs.writeFileSync(path.join(repo, ".git", "info", "exclude"), ".sd/\n", "utf8");

      const keepRel = "src/app.ts";
      const dropSdRel = ".sd/config.json";
      const dropNmRel = "node_modules/pkg/index.js";
      const keepExplicitRel = "node_modules/explicit.js";
      const createdAt = new Date(0).toISOString();
      const workspaceDir = repoWorkspaceDir(repo);
      const pendingFile = pendingPath(workspaceDir, "main");
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      fs.writeFileSync(
        pendingFile,
        `${JSON.stringify({
          version: 2,
          changelists: {
            default: {
              description: "<created by soda; use 'sd change' to add description>",
              files: [
                {
                  workspacePath: path.join(repo, dropSdRel),
                  depotPath: `//depot/${dropSdRel}`,
                  action: "add",
                  type: "text",
                  haveRev: "0",
                  openedAt: createdAt,
                  auto: true,
                },
                {
                  workspacePath: path.join(repo, dropNmRel),
                  depotPath: `//depot/${dropNmRel}`,
                  action: "add",
                  type: "text",
                  haveRev: "0",
                  openedAt: createdAt,
                  auto: true,
                },
                {
                  workspacePath: path.join(repo, keepRel),
                  depotPath: `//depot/${keepRel}`,
                  action: "edit",
                  type: "text",
                  haveRev: "head",
                  openedAt: createdAt,
                  auto: true,
                },
                {
                  workspacePath: path.join(repo, keepExplicitRel),
                  depotPath: `//depot/${keepExplicitRel}`,
                  action: "add",
                  type: "text",
                  haveRev: "0",
                  openedAt: createdAt,
                },
              ],
              createdAt,
              updatedAt: createdAt,
            },
          },
        }, null, 2)}\n`,
        "utf8",
      );

      const host = createHost(home).host;
      const before = await runChecks({ workingDir: repo, host }, false, undefined, ["ignored-opened"]);
      const reported = before.find((check) => check.name === "ignored-opened");
      assert.ok(reported, "doctor exposes an ignored-opened check");
      assert.equal(reported.ok, false);
      assert.match(reported.hint ?? "", /sd doctor fix/);
      const issueKinds = (reported.records ?? []).map((row) => row.issueKind);
      assert.ok(issueKinds.includes("ignored-opened"), "an issue record names ignored-opened");
      const issuePaths = (reported.records ?? []).map((row) => String(row.path ?? "").split(path.sep).join("/"));
      assert.ok(issuePaths.includes(".sd"), "reports the auto-opened .sd tree");
      assert.ok(issuePaths.includes("node_modules"), "reports the auto-opened node_modules tree");
      assert.equal(issuePaths.includes(keepRel), false, "does not report a non-ignored auto path");
      assert.equal(issuePaths.includes(keepExplicitRel), false, "does not report an explicit ignored path");
      const sdRecord = (reported.records ?? []).find((row) => String(row.path ?? "").split(path.sep).join("/") === ".sd");
      assert.match(String(sdRecord?.detail ?? ""), /1 auto-opened ignored path/);

      const after = await runChecks({ workingDir: repo, host }, true, undefined, ["ignored-opened"]);
      const fixed = after.find((check) => check.name === "ignored-opened");
      assert.ok(fixed, "doctor fix reports ignored-opened");
      assert.equal(fixed.ok, true);

      const pending = /* SAFETY: asserted as { changelists: { default: { files: Array<{ workspacePath: string; auto?: boolean }> } } }. */ JSON.parse(
        fs.readFileSync(pendingFile, "utf8"),
      ) as { changelists: { default: { files: Array<{ workspacePath: string; auto?: boolean }> } } };
      const remaining = pending.changelists.default.files.map((file) =>
        path.relative(repo, file.workspacePath).split(path.sep).join("/"),
      );
      assert.deepEqual(remaining.sort(), [keepExplicitRel, keepRel].sort());
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("ignored-opened drops auto .sd paths when exclude is missing", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const { dir, repo, home } = createDoctorFixture();
    try {
      const dropSdRel = ".sd/config.json";
      const keepRel = "src/app.ts";
      const createdAt = new Date(0).toISOString();
      const workspaceDir = repoWorkspaceDir(repo);
      const pendingFile = pendingPath(workspaceDir, "main");
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      fs.writeFileSync(
        pendingFile,
        `${JSON.stringify({
          version: 2,
          changelists: {
            default: {
              description: "<created by soda; use 'sd change' to add description>",
              files: [
                {
                  workspacePath: path.join(repo, dropSdRel),
                  depotPath: `//depot/${dropSdRel}`,
                  action: "add",
                  type: "text",
                  haveRev: "0",
                  openedAt: createdAt,
                  auto: true,
                },
                {
                  workspacePath: path.join(repo, keepRel),
                  depotPath: `//depot/${keepRel}`,
                  action: "edit",
                  type: "text",
                  haveRev: "head",
                  openedAt: createdAt,
                  auto: true,
                },
              ],
              createdAt,
              updatedAt: createdAt,
            },
          },
        }, null, 2)}\n`,
        "utf8",
      );

      const host = createHost(home).host;
      const after = await runChecks({ workingDir: repo, host }, true, undefined, ["ignored-opened"]);
      const fixed = after.find((check) => check.name === "ignored-opened");
      assert.ok(fixed, "doctor fix reports ignored-opened");
      assert.equal(fixed.ok, true);

      const pending = /* SAFETY: asserted as { changelists: { default: { files: Array<{ workspacePath: string }> } } }. */ JSON.parse(
        fs.readFileSync(pendingFile, "utf8"),
      ) as { changelists: { default: { files: Array<{ workspacePath: string }> } } };
      const remaining = pending.changelists.default.files.map((file) =>
        path.relative(repo, file.workspacePath).split(path.sep).join("/"),
      );
      assert.deepEqual(remaining, [keepRel]);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("ignored-opened groups many ignored files under one tree record", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const { dir, repo, home } = createDoctorFixture();
    try {
      fs.writeFileSync(path.join(repo, ".gitignore"), "node_modules/\n", "utf8");
      const createdAt = new Date(0).toISOString();
      const files = ["node_modules/a.js", "node_modules/b.js", "node_modules/pkg/c.js"].map((rel) => ({
        workspacePath: path.join(repo, rel),
        depotPath: `//depot/${rel}`,
        action: "add" as const,
        type: "text",
        haveRev: "0",
        openedAt: createdAt,
        auto: true,
      }));
      const workspaceDir = repoWorkspaceDir(repo);
      const pendingFile = pendingPath(workspaceDir, "main");
      fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
      fs.writeFileSync(
        pendingFile,
        `${JSON.stringify({
          version: 2,
          changelists: {
            default: {
              description: "<created by soda; use 'sd change' to add description>",
              files,
              createdAt,
              updatedAt: createdAt,
            },
          },
        }, null, 2)}\n`,
        "utf8",
      );

      const host = createHost(home).host;
      const before = await runChecks({ workingDir: repo, host }, false, undefined, ["ignored-opened"]);
      const reported = before.find((check) => check.name === "ignored-opened");
      assert.ok(reported, "doctor exposes an ignored-opened check");
      assert.equal(reported.ok, false);
      assert.equal((reported.records ?? []).length, 1);
      assert.equal(String(reported.records?.[0]?.path ?? "").split(path.sep).join("/"), "node_modules");
      assert.match(String(reported.records?.[0]?.detail ?? ""), /3 auto-opened ignored path/);

      const after = await runChecks({ workingDir: repo, host }, true, undefined, ["ignored-opened"]);
      const fixed = after.find((check) => check.name === "ignored-opened");
      assert.ok(fixed, "doctor fix reports ignored-opened");
      assert.equal(fixed.ok, true);

      const pending = /* SAFETY: asserted as { changelists: { default: { files: unknown[] } } }. */ JSON.parse(
        fs.readFileSync(pendingFile, "utf8"),
      ) as { changelists: { default: { files: unknown[] } } };
      assert.equal(pending.changelists.default.files.length, 0);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});

