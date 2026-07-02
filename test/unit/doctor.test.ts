import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setGitBackend, type GitBackend } from "../../src/platform/proc.js";

function createDoctorFixture() {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-doctor-unit-"));
  const repo = path.join(dir, "repo");
  const home = path.join(dir, "home");
  fs.mkdirSync(repo, { recursive: true });
  fs.mkdirSync(home, { recursive: true });
  fs.mkdirSync(path.join(repo, ".git"), { recursive: true });
  return { dir, repo, home };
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
    readJson: () => JSON.parse(stdout) as { ok: boolean; data: Record<string, unknown>[] },
    exitCode: () => exitCodeValue,
  };
}

async function withMockGitBackend<T>(fn: () => Promise<T>): Promise<T> {
  const backend: GitBackend = {
    run: () => ({ status: 0, stdout: Buffer.alloc(0), stderr: "" }),
    readHead: () => ({ sha: null, ref: null }),
  };
  setGitBackend(backend);
  try {
    return await fn();
  } finally {
    setGitBackend(null);
  }
}

// Smoke test: doctor module loads and runChecks-style shape is intact.
// Real environment checks belong in test/integration/.
describe("doctor", () => {
  it("imports without error", async () => {
    const mod = await import("../../src/commands/doctor.js");
    assert.equal(typeof mod.doctorCommand, "function");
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
      }, false)).find((c) => c.name === "node");
      assert.ok(node, "node check present");
      assert.equal(node!.ok, true, `node check must pass on the running supported Node ${process.versions.node}`);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("emits one actionable JSON record per .sd structure issue", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withMockGitBackend(async () => {
      try {
        const legacyPath = path.join(repo, ".sd", "blackbox");
        fs.mkdirSync(legacyPath, { recursive: true });
        fs.writeFileSync(path.join(legacyPath, "legacy.txt"), "legacy", "utf8");

        const strayPath = path.join(home, ".sd", "stray");
        fs.mkdirSync(strayPath, { recursive: true });
        fs.writeFileSync(path.join(strayPath, "note.txt"), "keep me", "utf8");

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: false }, { workingDir: repo, host: capture.host });
        const out = capture.readJson();
        assert.equal(out.ok, true);
        assert.equal(capture.exitCode(), 1);

        assert.equal(out.data.some((record) => record.name === "node"), false);
        const repoIssue = out.data.find((record) => record.name === "repo-sd-structure" && record.path === legacyPath);
        const profileIssue = out.data.find((record) => record.name === "profile-sd-structure" && record.path === strayPath);
        assert.ok(repoIssue, "repo .sd issue record present");
        assert.ok(profileIssue, "profile .sd issue record present");
        assert.equal(repoIssue!.recordType, "issue");
        assert.equal(repoIssue!.ok, false);
        assert.match(String(repoIssue!.detail), /(legacy|content|contains)/i);
        assert.equal(repoIssue!.action, "run sd doctor --fix");
        assert.equal(profileIssue!.recordType, "issue");
        assert.equal(profileIssue!.ok, false);
        assert.match(String(profileIssue!.detail), /(noncanonical|content|contains)/i);
        assert.equal(profileIssue!.action, "run sd doctor --fix");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("emits one JSON result per .sd structure issue during fix", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withMockGitBackend(async () => {
      try {
        const legacyPath = path.join(repo, ".sd", "blackbox");
        fs.mkdirSync(legacyPath, { recursive: true });
        fs.writeFileSync(path.join(legacyPath, "legacy.txt"), "legacy", "utf8");

        const strayPath = path.join(home, ".sd", "stray");
        fs.mkdirSync(strayPath, { recursive: true });
        fs.writeFileSync(path.join(strayPath, "note.txt"), "keep me", "utf8");

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: true }, { workingDir: repo, host: capture.host });
        const out = capture.readJson();
        assert.equal(out.ok, true);

        assert.equal(fs.existsSync(legacyPath), false);
        assert.equal(fs.existsSync(strayPath), false);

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

  it("audits the default sidequest root under the command host home", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withMockGitBackend(async () => {
      try {
        const strayPath = path.join(home, ".sd", "sidequests", "stray");
        fs.mkdirSync(strayPath, { recursive: true });
        fs.writeFileSync(path.join(strayPath, "leftover.txt"), "junk", "utf8");

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: false }, { workingDir: repo, host: capture.host });
        const out = capture.readJson();

        const sidequestIssue = out.data.find((record) => record.name === "sidequest-root" && record.path === strayPath);
        assert.ok(sidequestIssue, "sidequest-root issue is reported from the command host home");
        assert.equal(sidequestIssue!.recordType, "issue");
        assert.equal(sidequestIssue!.ok, false);
        assert.equal(sidequestIssue!.issueKind, "reclaimable-directory");
        assert.equal(capture.exitCode(), 1);
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });

  it("repairs structural issues without taking undo snapshots of the broken tree", async () => {
    const { dir, repo, home } = createDoctorFixture();
    await withMockGitBackend(async () => {
      try {
        const workspaceDir = path.join(repo, ".sd");
        const legacyPath = path.join(workspaceDir, "blackbox");
        fs.mkdirSync(legacyPath, { recursive: true });
        fs.writeFileSync(path.join(legacyPath, "legacy.txt"), "legacy", "utf8");

        const { doctorCommand } = await import("../../src/commands/doctor.js");
        const capture = createHost(home);
        await doctorCommand({ fix: true }, { workingDir: repo, host: capture.host });

        assert.equal(fs.existsSync(legacyPath), false);
        assert.equal(fs.existsSync(path.join(workspaceDir, "journal", "undo", "snapshots")), false);
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    });
  });
});
