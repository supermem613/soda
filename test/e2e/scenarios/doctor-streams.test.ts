import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";

import { TestRepo } from "../harness.js";

interface DoctorStreamRecord {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
}

interface StreamsFixture {
  schemaVersion: number;
  streams: Record<string, {
    name: string;
    createdAt: string;
    remote?: string;
    remoteBranch?: string;
    lastPushedTip?: string;
  }>;
  current: Record<string, string>;
  defaultBranch?: string;
}

function parseDoctorStreamData(stdout: string): DoctorStreamRecord[] {
  return (JSON.parse(stdout) as { data: DoctorStreamRecord[] }).data;
}

function findRecord(records: DoctorStreamRecord[], name: string): DoctorStreamRecord | undefined {
  return records.find((record) => record.name === name);
}

function writeStreamsState(repo: TestRepo, content: unknown): void {
  const workspaceDir = path.join(repo.cwd, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  const filePath = path.join(workspaceDir, "streams.json");
  fs.writeFileSync(filePath, `${JSON.stringify(content, null, 2)}\n`, "utf8");
}

function streamsStateFixture(): StreamsFixture {
  return {
    schemaVersion: 3,
    streams: {
      default: {
        name: "default",
        createdAt: new Date(0).toISOString(),
      },
    },
    current: {
      main: "default",
    },
    defaultBranch: "main",
  };
}

describe("sd doctor streams", () => {
  it("reports and repairs a missing current pointer", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      writeStreamsState(repo, {
        ...streamsStateFixture(),
        current: {},
      });

      const read = await repo.runSd(["doctor", "streams"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const currentPointer = findRecord(records, "streams-current-pointer");
      assert.ok(currentPointer, "doctor streams reports the current-pointer issue");
      assert.equal(currentPointer!.ok, false);

      const fixed = await repo.runSd(["doctor", "streams", "--fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      const fixedRecords = parseDoctorStreamData(fixed.stdout);
      const fixedPointer = findRecord(fixedRecords, "streams-current-pointer");
      assert.ok(fixedPointer, "doctor streams reports the repaired current-pointer check");
      assert.equal(fixedPointer!.ok, true);

      const persisted = JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { current: Record<string, string> };
      assert.equal(persisted.current.main, "default");
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs a missing default binding", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const fixture = streamsStateFixture();
      delete fixture.defaultBranch;
      writeStreamsState(repo, fixture);

      const read = await repo.runSd(["doctor", "streams"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const defaultBinding = findRecord(records, "streams-default-binding");
      assert.ok(defaultBinding, "doctor streams reports the missing default binding");
      assert.equal(defaultBinding!.ok, false);

      const fixed = await repo.runSd(["doctor", "streams", "--fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      const fixedRecords = parseDoctorStreamData(fixed.stdout);
      const fixedBinding = findRecord(fixedRecords, "streams-default-binding");
      assert.ok(fixedBinding, "doctor streams reports the repaired default binding");
      assert.equal(fixedBinding!.ok, true);

      const persisted = JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { defaultBranch?: string };
      assert.equal(persisted.defaultBranch, "main");
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs a branch mismatch", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const fixture = streamsStateFixture();
      fixture.defaultBranch = "feature";
      writeStreamsState(repo, fixture);

      const read = await repo.runSd(["doctor", "streams"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const branchMismatch = findRecord(records, "streams-branch-mismatch");
      assert.ok(branchMismatch, "doctor streams reports a branch mismatch");
      assert.equal(branchMismatch!.ok, false);

      const fixed = await repo.runSd(["doctor", "streams", "--fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      const fixedRecords = parseDoctorStreamData(fixed.stdout);
      const fixedMismatch = findRecord(fixedRecords, "streams-branch-mismatch");
      assert.ok(fixedMismatch, "doctor streams reports the repaired branch mismatch");
      assert.equal(fixedMismatch!.ok, true);

      const persisted = JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { defaultBranch?: string };
      assert.equal(persisted.defaultBranch, "main");
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs a remote/upstream mismatch", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const fixture = streamsStateFixture();
      fixture.streams.default = {
        name: "default",
        createdAt: new Date(0).toISOString(),
        remote: "origin",
        remoteBranch: "feature",
      };
      writeStreamsState(repo, fixture);

      const read = await repo.runSd(["doctor", "streams"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const remoteMismatch = findRecord(records, "streams-remote-upstream");
      assert.ok(remoteMismatch, "doctor streams reports a remote/upstream mismatch");
      assert.equal(remoteMismatch!.ok, false);

      const fixed = await repo.runSd(["doctor", "streams", "--fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      const fixedRecords = parseDoctorStreamData(fixed.stdout);
      const fixedMismatch = findRecord(fixedRecords, "streams-remote-upstream");
      assert.ok(fixedMismatch, "doctor streams reports the repaired remote/upstream mismatch");
      assert.equal(fixedMismatch!.ok, true);

      const persisted = JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { streams: Record<string, { remoteBranch?: string }> };
      assert.equal(persisted.streams.default.remoteBranch, "main");
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs a legacy streams.json schema", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      writeStreamsState(repo, {
        version: 2,
        streams: {
          default: {
            name: "default",
            createdAt: new Date(0).toISOString(),
          },
        },
        bindings: {
          main: "default",
        },
      });

      const read = await repo.runSd(["doctor", "streams"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const schemaRecord = findRecord(records, "streams-schema");
      assert.ok(schemaRecord, "doctor streams reports the legacy schema issue");
      assert.equal(schemaRecord!.ok, false);

      const fixed = await repo.runSd(["doctor", "streams", "--fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      const fixedRecords = parseDoctorStreamData(fixed.stdout);
      const fixedSchema = findRecord(fixedRecords, "streams-schema");
      assert.ok(fixedSchema, "doctor streams reports the repaired schema state");
      assert.equal(fixedSchema!.ok, true);

      const persisted = JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(persisted.schemaVersion, 3);
      assert.equal("version" in persisted, false);
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs a legacy streams.json schema without an explicit schemaVersion", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      writeStreamsState(repo, {
        streams: {
          default: {
            name: "default",
            createdAt: new Date(0).toISOString(),
          },
        },
        current: {
          main: "default",
        },
        defaultBranch: "main",
      });

      const read = await repo.runSd(["doctor", "streams"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const schemaRecord = findRecord(records, "streams-schema");
      assert.ok(schemaRecord, "doctor streams reports the missing-schemaVersion issue");
      assert.equal(schemaRecord!.ok, false);

      const fixed = await repo.runSd(["doctor", "streams", "--fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      const fixedRecords = parseDoctorStreamData(fixed.stdout);
      const fixedSchema = findRecord(fixedRecords, "streams-schema");
      assert.ok(fixedSchema, "doctor streams reports the repaired missing-schemaVersion state");
      assert.equal(fixedSchema!.ok, true);

      const persisted = JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(persisted.schemaVersion, 3);
      assert.equal("version" in persisted, false);
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs mixed old and current stream schema markers", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      writeStreamsState(repo, {
        ...streamsStateFixture(),
        version: 2,
      });

      const read = await repo.runSd(["doctor", "streams"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const schemaRecord = findRecord(records, "streams-schema");
      assert.ok(schemaRecord, "doctor streams reports the mixed-schema issue");
      assert.equal(schemaRecord!.ok, false);

      const fixed = await repo.runSd(["doctor", "streams", "--fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);
      const fixedRecords = parseDoctorStreamData(fixed.stdout);
      const fixedSchema = findRecord(fixedRecords, "streams-schema");
      assert.ok(fixedSchema, "doctor streams reports the repaired mixed-schema state");
      assert.equal(fixedSchema!.ok, true);

      const persisted = JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(persisted.schemaVersion, 3);
      assert.equal("version" in persisted, false);
    } finally {
      repo.destroy();
    }
  });
});
