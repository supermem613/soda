import path from "node:path";
import os from "node:os";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";
import { isRuntimeNumber, isRuntimeString } from "../../src/domain/runtime-type.js";
import type { JsonObject } from "../../src/domain/json.js";

interface PerfPhase {
  name?: string;
  payload?: JsonObject;
}

interface PerfReport {
  schemaVersion: number;
  phases: PerfPhase[];
}

function readPerfReport(repo: TestRepo): PerfReport {
  const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
  assert.ok(fs.existsSync(perfDir), perfDir);
  const files = fs.readdirSync(perfDir);
  assert.equal(files.length, 1, `expected a single perf report, got ${files.join(",")}`);
  return /* SAFETY: asserted as PerfReport. */ JSON.parse(
    fs.readFileSync(path.join(perfDir, files[0]), "utf8"),
  ) as PerfReport;
}

function phasePayload(repo: TestRepo, name: string, outcome: "success" | "error" = "success"): JsonObject {
  const report = readPerfReport(repo);
  const phase = report.phases.find((candidate) => candidate.name === name);
  assert.ok(phase, `missing phase ${name}: ${JSON.stringify(report)}`);
  assert.equal(phase.payload?.outcome, outcome, JSON.stringify(phase));
  assert.ok(phase.payload, JSON.stringify(phase));
  return phase.payload;
}

function assertJsonResult(result: { status: number; stdout: string; stderr: string }, label: string): void {
  assert.equal(result.status, 0, `${label}: ${result.stderr || result.stdout}`);
  const payload = /* SAFETY: asserted as { ok: boolean }. */ JSON.parse(result.stdout) as { ok: boolean };
  assert.equal(payload.ok, true, `${label} must return a JSON success envelope`);
}

function assertOptionalNumeric(payload: JsonObject, keys: string[]): void {
  for (const key of keys) {
    if (key in payload) {
      assert.ok(isRuntimeNumber(payload[key]), `${key} must be numeric`);
    }
  }
}

function setupDivergedRemote(repo: TestRepo): string {
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-perf-reconcile-")));
  const remote = path.join(tmp, "remote.git");
  assert.equal(repo.runGit(["init", "--bare", "-b", "main", remote]).status, 0, "bare remote");
  repo.runGit(["remote", "remove", "origin"]);
  assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0, "add origin");
  assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0, "seed push");

  const upstream = path.join(tmp, "upstream");
  fs.mkdirSync(upstream, { recursive: true });
  assert.equal(repo.runGitIn(upstream, ["init"]).status, 0, "upstream init");
  repo.runGitIn(upstream, ["remote", "remove", "origin"]);
  assert.equal(repo.runGitIn(upstream, ["remote", "add", "origin", remote]).status, 0, "upstream remote");
  assert.equal(repo.runGitIn(upstream, ["fetch", "-q", "origin", "main"]).status, 0, "upstream fetch");
  assert.equal(repo.runGitIn(upstream, ["reset", "--hard", "FETCH_HEAD"]).status, 0, "upstream reset");
  assert.equal(repo.runGitIn(upstream, ["config", "user.email", "perf@test"]).status, 0, "upstream email");
  assert.equal(repo.runGitIn(upstream, ["config", "user.name", "perf"]).status, 0, "upstream name");
  fs.writeFileSync(path.join(upstream, "file.txt"), "remote\n");
  assert.equal(repo.runGitIn(upstream, ["add", "file.txt"]).status, 0, "upstream add");
  assert.equal(repo.runGitIn(upstream, ["commit", "-qm", "remote"]).status, 0, "upstream commit");
  assert.equal(repo.runGitIn(upstream, ["push", "-q", "origin", "HEAD:main"]).status, 0, "upstream push");
  return tmp;
}

describe("perf report", () => {
  it("perf off: no report and valid JSON stdout", async () => {
    const repo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    try {
      const r = await repo.runSdRaw(["status"]);
      assert.equal(r.status, 0, r.stderr);
      const payload = /* SAFETY: asserted as { ok: boolean }. */ JSON.parse(r.stdout) as { ok: boolean };
      assert.equal(payload.ok, true);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      assert.ok(!fs.existsSync(perfDir) || fs.readdirSync(perfDir).length === 0, perfDir);
      assert.equal(r.stderr.includes("perf report:"), false, r.stderr);
    } finally {
      repo.destroy();
    }
  });

  it("perf on via -z flag: writes report with runtime and git spans", async () => {
    const repo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    try {
      const r = await repo.runSdRaw(["status", "-z"]);
      assert.equal(r.status, 0, r.stderr);
      const payload = /* SAFETY: asserted as { ok: boolean }. */ JSON.parse(r.stdout) as { ok: boolean };
      assert.equal(payload.ok, true);

      assert.ok(r.stderr.includes("perf report:"), r.stderr);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      assert.ok(fs.existsSync(perfDir), perfDir);
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected a single perf report, got ${files.join(",")}`);
      const reportPath = path.join(perfDir, files[0]);
      const report = /* SAFETY: asserted as { schemaVersion: number; phases: Array<{ name?: string }>; }. */ JSON.parse(fs.readFileSync(reportPath, "utf8")) as {
        schemaVersion: number;
        phases: Array<{ name?: string }>;
      };

      assert.equal(report.schemaVersion, 1);
      assert.ok(Array.isArray(report.phases), "report.phases should be an array");
      assert.ok(report.phases.length > 0, JSON.stringify(report));
      assert.ok(
        report.phases.some((phase) => isRuntimeString(phase.name) && phase.name.startsWith("git:"))
          || report.phases.some((phase) => isRuntimeString(phase.name) && phase.name.startsWith("runtime:")),
        JSON.stringify(report),
      );
    } finally {
      repo.destroy();
    }
  });

  it("reports stable command phases with aggregate work counts", async () => {
    const revertRepo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    try {
      await revertRepo.open("edit", ["file.txt"], { content: "changed\n" });
      const result = await revertRepo.runSdRaw(["revert", "file.txt", "-z"]);
      assertJsonResult(result, "revert");
      const payload = phasePayload(revertRepo, "revert:restore");
      assert.equal(payload.attemptedPaths, 1);
      assert.equal(payload.reverted, 1);
      assert.equal(payload.warnings, 0);
      assert.equal(payload.errors, 0);
    } finally {
      revertRepo.destroy();
    }

    for (const command of ["pull", "sync"] as const) {
      const repo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
      let tmp: string | undefined;
      try {
        tmp = setupDivergedRemote(repo);
        const result = await repo.runSdRaw([command, "-n", "-z"]);
        assertJsonResult(result, command);
        const payload = phasePayload(repo, `${command}:reconcile`);
        assert.equal(payload.resultRecords, 1);
        assert.equal(payload.ahead, 0);
        assert.equal(payload.behind, 1);
        assertOptionalNumeric(payload, ["unionedPaths", "integratedPaths", "conflictPaths"]);
      } finally {
        repo.destroy();
        if (tmp) {
          fs.rmSync(tmp, { recursive: true, force: true });
        }
      }
    }

    const pushRepo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    let pushTmp: string | undefined;
    try {
      pushTmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-perf-push-")));
      const remote = path.join(pushTmp, "remote.git");
      assert.equal(pushRepo.runGit(["init", "--bare", "-b", "main", remote]).status, 0, "bare push remote");
      pushRepo.runGit(["remote", "remove", "origin"]);
      assert.equal(pushRepo.runGit(["remote", "add", "origin", remote]).status, 0, "push remote");
      assert.equal(pushRepo.runGit(["push", "-q", "origin", "main"]).status, 0, "push seed");
      await pushRepo.open("edit", ["file.txt"], { content: "local\n" });
      assertJsonResult(await pushRepo.runSdRaw(["submit", "-d", "local"]), "push setup submit");
      const result = await pushRepo.runSdRaw(["push", "-z"]);
      assertJsonResult(result, "push");
      const payload = phasePayload(pushRepo, "push:publish");
      assert.equal(payload.resultRecords, 1);
      assert.equal(payload.published, 1);
      assertOptionalNumeric(payload, ["ahead", "behind"]);
    } finally {
      pushRepo.destroy();
      if (pushTmp) {
        fs.rmSync(pushTmp, { recursive: true, force: true });
      }
    }

    const submitRepo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    try {
      await submitRepo.open("edit", ["file.txt"], { content: "submitted\n" });
      const result = await submitRepo.runSdRaw(["submit", "-d", "submit", "-z"]);
      assertJsonResult(result, "submit");
      const payload = phasePayload(submitRepo, "submit:commit");
      assert.equal(payload.submittedFiles, 1);
      assert.equal(payload.alreadySubmitted, false);
    } finally {
      submitRepo.destroy();
    }

    const errorRepo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    try {
      const result = await errorRepo.runSdRaw(["submit", "-d", "error", "-z"]);
      assert.notEqual(result.status, 0);
      JSON.parse(result.stdout);
      phasePayload(errorRepo, "submit:commit", "error");
    } finally {
      errorRepo.destroy();
    }
  });
});
