import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";
import type { JsonObject } from "../../src/domain/json.js";

import { TestRepo } from "./harness.js";

interface DoctorStreamRecord {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
  issueKind?: string;
  path?: string;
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
  return (/* SAFETY: asserted as { data: DoctorStreamRecord[] }. */ JSON.parse(stdout) as { data: DoctorStreamRecord[] }).data;
}

function findRecord(records: DoctorStreamRecord[], name: string): DoctorStreamRecord | undefined {
  return records.find((record) => record.name === name);
}

function writeStreamsState<TUnparsed>(repo: TestRepo, content: TUnparsed): void {
  const workspaceDir = path.join(repo.cwd, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  const filePath = path.join(workspaceDir, "streams.json");
  fs.writeFileSync(filePath, `${JSON.stringify(content, null, 2)}\n`, "utf8");
}

function streamsStateFixture(): StreamsFixture {
  return {
    schemaVersion: 4,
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

describe("sd doctor stream diagnostics", () => {
  it("reports and repairs a missing current pointer", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      writeStreamsState(repo, {
        ...streamsStateFixture(),
        current: {},
      });

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const currentPointer = findRecord(records, "streams-current-pointer");
      assert.ok(currentPointer, "doctor reports the current-pointer issue");
      assert.equal(currentPointer!.ok, false);
      const afterRead = /* SAFETY: asserted as { current: Record<string, string> }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { current: Record<string, string> };
      assert.equal(afterRead.current.main, undefined, "plain doctor reports missing current binding without repairing it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { current: Record<string, string> }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { current: Record<string, string> };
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

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const defaultBinding = findRecord(records, "streams-default-binding");
      assert.ok(defaultBinding, "doctor reports the missing default binding");
      assert.equal(defaultBinding!.ok, false);
      const afterRead = /* SAFETY: asserted as { defaultBranch?: string }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { defaultBranch?: string };
      assert.equal(afterRead.defaultBranch, undefined, "plain doctor reports missing default binding without repairing it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { defaultBranch?: string }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { defaultBranch?: string };
      assert.equal(persisted.defaultBranch, "main");
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs a missing current stream entry", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      writeStreamsState(repo, {
        schemaVersion: 4,
        streams: {},
        current: {
          main: "default",
        },
        defaultBranch: "main",
      });

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const streamEntry = findRecord(records, "streams-stream-entry");
      assert.ok(streamEntry, "doctor reports the missing stream entry");
      assert.equal(streamEntry!.ok, false);
      const afterRead = /* SAFETY: asserted as { streams: JsonObject }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { streams: JsonObject };
      assert.equal(afterRead.streams.default, undefined, "plain doctor reports missing stream entry without repairing it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { streams: JsonObject }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { streams: JsonObject };
      assert.ok(persisted.streams.default, "doctor fix restores the missing current stream entry");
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

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const branchMismatch = findRecord(records, "streams-branch-mismatch");
      assert.ok(branchMismatch, "doctor reports a branch mismatch");
      assert.equal(branchMismatch!.ok, false);
      const afterRead = /* SAFETY: asserted as { defaultBranch?: string }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { defaultBranch?: string };
      assert.equal(afterRead.defaultBranch, "feature", "plain doctor reports branch mismatch without repairing it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { defaultBranch?: string }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { defaultBranch?: string };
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

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const remoteMismatch = findRecord(records, "streams-remote-upstream");
      assert.ok(remoteMismatch, "doctor reports a remote/upstream mismatch");
      assert.equal(remoteMismatch!.ok, false);
      const afterRead = /* SAFETY: asserted as { streams: Record<string, { remoteBranch?: string }> }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { streams: Record<string, { remoteBranch?: string }> };
      assert.equal(afterRead.streams.default.remoteBranch, "feature", "plain doctor reports remote branch mismatch without repairing it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { streams: Record<string, { remoteBranch?: string }> }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { streams: Record<string, { remoteBranch?: string }> };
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

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const schemaRecord = findRecord(records, "streams-schema");
      assert.ok(schemaRecord, "doctor reports the legacy schema issue");
      assert.equal(schemaRecord!.ok, false);
      const afterRead = /* SAFETY: asserted as { schemaVersion?: number; version?: number }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(afterRead.version, 2, "plain doctor reports legacy schema without migrating it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { schemaVersion?: number; version?: number }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(persisted.schemaVersion, 4);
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

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const schemaRecord = findRecord(records, "streams-schema");
      assert.ok(schemaRecord, "doctor reports the missing-schemaVersion issue");
      assert.equal(schemaRecord!.ok, false);
      const afterRead = /* SAFETY: asserted as { schemaVersion?: number; version?: number }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(afterRead.schemaVersion, undefined, "plain doctor reports missing schemaVersion without migrating it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { schemaVersion?: number; version?: number }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(persisted.schemaVersion, 4);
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

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const schemaRecord = findRecord(records, "streams-schema");
      assert.ok(schemaRecord, "doctor reports the mixed-schema issue");
      assert.equal(schemaRecord!.ok, false);
      const afterRead = /* SAFETY: asserted as { schemaVersion?: number; version?: number }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(afterRead.version, 2, "plain doctor reports mixed stream schema markers without repairing them");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { schemaVersion?: number; version?: number }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { schemaVersion?: number; version?: number };
      assert.equal(persisted.schemaVersion, 4);
      assert.equal("version" in persisted, false);
    } finally {
      repo.destroy();
    }
  });

  it("reports and repairs a named stream whose HEAD is attached to a branch", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      writeStreamsState(repo, {
        schemaVersion: 4,
        streams: {
          default: { name: "default", createdAt: new Date(0).toISOString() },
          main: { name: "main", createdAt: new Date(0).toISOString(), remoteBranch: "main" },
        },
        current: { main: "main" },
        defaultBranch: "main",
      });

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = parseDoctorStreamData(read.stdout);
      const attachedNamed = findRecord(records, "streams-named-attached-head");
      assert.ok(attachedNamed, "doctor reports the named-stream attached-head issue");
      assert.equal(attachedNamed!.ok, false);
      const afterRead = /* SAFETY: asserted as { current: Record<string, string> }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { current: Record<string, string> };
      assert.equal(afterRead.current.main, "main", "plain doctor reports the issue without repairing it");

      const fixed = await repo.runSd(["doctor", "fix"]);
      assert.equal(fixed.status, 0, fixed.stdout);

      const persisted = /* SAFETY: asserted as { current: Record<string, string>; defaultBranch?: string }. */ JSON.parse(fs.readFileSync(path.join(repo.workspaceRepoDir(), "streams.json"), "utf8")) as { current: Record<string, string>; defaultBranch?: string };
      assert.equal(persisted.current.main, "default", "doctor fix rebinds the worktree to the default stream");
      assert.equal(persisted.defaultBranch, "main");
    } finally {
      repo.destroy();
    }
  });

  it("reports registered atomic temp residue", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const workspaceRoot = path.join(repo.cwd, ".sd");
      fs.mkdirSync(workspaceRoot, { recursive: true });

      const residuePaths = [
        path.join(workspaceRoot, "streams.json.tmp.12345.1700000000000"),
        path.join(workspaceRoot, "meta.json.tmp.12345.1700000000000"),
      ];

      const stale = new Date(Date.now() - 60 * 60_000);
      for (const residuePath of residuePaths) {
        fs.writeFileSync(residuePath, "residue\n", "utf8");
        fs.utimesSync(residuePath, stale, stale);
      }

      const read = await repo.runSd(["doctor"]);
      assert.ok(read.status === 0 || read.status === 1, read.stdout);

      const records = parseDoctorStreamData(read.stdout);
      const streamResidue = records.find((record) => {
        const recordPath = record.path ? (path.isAbsolute(record.path) ? record.path : path.join(repo.cwd, record.path)) : undefined;
        return recordPath === residuePaths[0] && (record.issueKind === "stray" || record.issueKind?.toLowerCase().includes("temp") || record.issueKind?.toLowerCase().includes("residue"));
      });
      assert.ok(streamResidue, "doctor reports registered atomic temp residue");

      const metaResidue = records.find((record) => {
        const recordPath = record.path ? (path.isAbsolute(record.path) ? record.path : path.join(repo.cwd, record.path)) : undefined;
        return recordPath === residuePaths[1] && (record.issueKind === "stray" || record.issueKind?.toLowerCase().includes("temp") || record.issueKind?.toLowerCase().includes("residue"));
      });
      assert.ok(metaResidue, "doctor reports registered atomic temp residue");
    } finally {
      repo.destroy();
    }
  });
});
