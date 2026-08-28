import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import type { JsonObject } from "../../src/domain/json.js";

import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

interface DoctorRecord {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
}

interface RepoMeta {
  repoPath?: string | null;
  originUrl?: string | null;
  firstCommitSha?: string | null;
}

function doctorData(stdout: string): DoctorRecord[] {
  return (/* SAFETY: asserted as { data: DoctorRecord[] }. */ JSON.parse(stdout) as { data: DoctorRecord[] }).data;
}

function readMeta(repo: TestRepo): RepoMeta {
  fs.mkdirSync(path.join(repo.cwd, ".sd"), { recursive: true });
  const metaPath = path.join(repo.workspaceRepoDir(), "meta.json");
  if (!fs.existsSync(metaPath)) {
    return {};
  }
  return /* SAFETY: asserted as RepoMeta. */ JSON.parse(fs.readFileSync(metaPath, "utf8")) as RepoMeta;
}

function writeMeta(repo: TestRepo, patch: Partial<RepoMeta>): void {
  fs.mkdirSync(path.join(repo.cwd, ".sd"), { recursive: true });
  const metaPath = path.join(repo.workspaceRepoDir(), "meta.json");
  const current = fs.existsSync(metaPath) ? (/* SAFETY: asserted as RepoMeta. */ JSON.parse(fs.readFileSync(metaPath, "utf8")) as RepoMeta) : {};
  const next = { ...current, ...patch };
  fs.writeFileSync(metaPath, `${JSON.stringify(next, null, 2)}\n`, "utf8");
}

function withOrigin(repo: TestRepo): string {
  const remote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-remote-"))) + path.sep + "remote.git";
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
  assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
  const push = repo.runGit(["push", "-q", "origin", "main"]);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);
  return remote;
}

function findDoctorRecord(records: DoctorRecord[], name: string): DoctorRecord | undefined {
  return records.find((record) => record.name === name);
}

describe("sd doctor repo metadata", () => {
  it("reports and repairs stale repo metadata against live git state", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const originUrl = withOrigin(repo);
      assert.equal((await repo.runSd(["doctor"])).status, 0);
      writeMeta(repo, {
        repoPath: "/old/path",
        originUrl: null,
        firstCommitSha: null,
      });

      const before = readMeta(repo);

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = doctorData(read.stdout);
      assert.ok(findDoctorRecord(records, "repo-meta-path"), read.stdout);
      assert.ok(findDoctorRecord(records, "repo-meta-origin-url"), read.stdout);
      assert.ok(findDoctorRecord(records, "repo-meta-first-commit"), read.stdout);
      assert.equal(findDoctorRecord(records, "repo-meta-path")?.ok, false, read.stdout);
      assert.equal(findDoctorRecord(records, "repo-meta-origin-url")?.ok, false, read.stdout);
      assert.equal(findDoctorRecord(records, "repo-meta-first-commit")?.ok, false, read.stdout);
      assert.deepEqual(readMeta(repo), before, "plain doctor should not mutate repo metadata");

      const fix = await repo.runSd(["doctor", "fix"]);
      assert.equal(fix.status, 0, fix.stdout);
      const repaired = readMeta(repo);
      assert.equal(repaired.repoPath, repo.cwd);
      assert.equal(repaired.originUrl, originUrl);
      assert.equal(repaired.firstCommitSha, repo.runGit(["rev-list", "--max-parents=0", "HEAD"]).stdout.trim());

      const preview = await repo.runSd(["push", "-n"]);
      assert.equal(preview.status, 0, preview.stdout);
      const previewEnvelope = /* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(preview.stdout) as { data: Array<JsonObject> };
      const previewRecord = previewEnvelope.data.find((record) => record.status === "preview" && record.branch === "main");
      assert.ok(previewRecord, preview.stdout);
    } finally {
      repo.destroy();
    }
  });

  it("reports stale origin metadata before push still fails", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      withOrigin(repo);
      assert.equal((await repo.runSd(["doctor"])).status, 0);
      writeMeta(repo, { originUrl: null });

      const push = await repo.runSd(["push", "-n"]);
      assert.notEqual(push.status, 0, push.stdout);
      assert.match(push.stdout, /no remote 'origin' configured/i);

      const doctor = await repo.runSd(["doctor"]);
      assert.equal(doctor.status, 1, doctor.stdout);
      const records = doctorData(doctor.stdout);
      const originRecord = findDoctorRecord(records, "repo-meta-origin-url");
      assert.ok(originRecord, doctor.stdout);
      assert.equal(originRecord?.ok, false, doctor.stdout);

      assert.equal(readMeta(repo).originUrl, null);
    } finally {
      repo.destroy();
    }
  });
});
