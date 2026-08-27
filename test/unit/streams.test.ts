import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DEFAULT_STREAM } from "../../src/domain/types.js";
import { readStreams, repairStreamsState } from "../../src/workspace/streams.js";

type MakeWorkspaceFixtureResultContract = { workspaceDir: string; streamsPath: string; root: string };
function makeWorkspaceFixture(): MakeWorkspaceFixtureResultContract {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-streams-")));
  const workspaceDir = path.join(root, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  return { workspaceDir, streamsPath: path.join(workspaceDir, "streams.json"), root };
}

function writeStreamsState<TUnparsed>(workspaceDir: string, state: TUnparsed): void {
  fs.writeFileSync(path.join(workspaceDir, "streams.json"), `${JSON.stringify(state, null, 2)}\n`, "utf8");
}

function cleanup(root: string): void {
  fs.rmSync(root, { recursive: true, force: true });
}

function isDoctorRepairError<TUnparsed>(err: TUnparsed): boolean {
  type AssertionContract = { hint?: unknown };
return err instanceof Error
    && /legacy schema version/.test(err.message)
    && "hint" in err
    && /sd doctor fix/.test(String((/* SAFETY: asserted as AssertionContract. */ err as AssertionContract).hint));
}

describe("workspace stream migrations", () => {
  it("rejects a v1 store unless explicit migration is requested", () => {
    const fixture = makeWorkspaceFixture();
    try {
      writeStreamsState(fixture.workspaceDir, {
        version: 1,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
          feature: { name: "feature", createdAt: "2024-01-01T00:00:00.000Z" },
        },
        bindings: { main: "default" },
      });

      assert.throws(() => readStreams(fixture.workspaceDir, { wtName: "main" }), isDoctorRepairError);

      const state = readStreams(fixture.workspaceDir, { wtName: "main", migrate: true });
      assert.equal(state.schemaVersion, 4);
      assert.ok(state.streams[DEFAULT_STREAM]);
      assert.equal(state.streams.feature?.name, "feature");
      assert.deepEqual(state.current, { main: DEFAULT_STREAM });
      assert.equal(fs.existsSync(fixture.streamsPath), true);
    } finally {
      cleanup(fixture.root);
    }
  });

  it("rejects a v2 store unless explicit migration is requested", () => {
    const fixture = makeWorkspaceFixture();
    try {
      writeStreamsState(fixture.workspaceDir, {
        schemaVersion: 2,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
          feature: { name: "feature", createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: { main: DEFAULT_STREAM, feature: "feature" },
      });

      assert.throws(() => readStreams(fixture.workspaceDir, { wtName: "other" }), isDoctorRepairError);

      const state = readStreams(fixture.workspaceDir, { wtName: "other", migrate: true });
      assert.equal(state.schemaVersion, 4);
      assert.equal(state.current.main, DEFAULT_STREAM);
      assert.equal(state.current.feature, "feature");
      assert.equal(state.current.other, DEFAULT_STREAM);
    } finally {
      cleanup(fixture.root);
    }
  });

  it("repairs missing default stream metadata from explicit branch inputs", () => {
    const fixture = makeWorkspaceFixture();
    try {
      writeStreamsState(fixture.workspaceDir, {
        schemaVersion: 2,
        streams: {
          feature: { name: "feature", createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: { main: "feature" },
      });

      const migrated = readStreams(fixture.workspaceDir, { wtName: "main", migrate: true });
      assert.ok(migrated.streams[DEFAULT_STREAM], "the default stream is created");
      assert.equal(migrated.current.main, "feature", "an existing current binding is preserved");

      const repaired = repairStreamsState(migrated, { wtName: "main", headRef: "refs/heads/main" });
      assert.equal(repaired.defaultBranch, "main", "the default branch is backfilled");
      assert.equal(repaired.current.main, "feature", "the existing current binding stays intact");
    } finally {
      cleanup(fixture.root);
    }
  });

  it("rejects unknown future schema versions", () => {
    const fixture = makeWorkspaceFixture();
    try {
      writeStreamsState(fixture.workspaceDir, {
        schemaVersion: 99,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
        },
      });

      assert.throws(() => readStreams(fixture.workspaceDir), /version 99/);
    } finally {
      cleanup(fixture.root);
    }
  });

  it("rejects mixed old and current stream schema markers unless explicit migration is requested", () => {
    const fixture = makeWorkspaceFixture();
    try {
      writeStreamsState(fixture.workspaceDir, {
        schemaVersion: 3,
        version: 2,
        streams: {
          [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: "2024-01-01T00:00:00.000Z" },
        },
        current: { main: DEFAULT_STREAM },
      });

      assert.throws(() => readStreams(fixture.workspaceDir, { wtName: "main" }), isDoctorRepairError);

      const state = readStreams(fixture.workspaceDir, { wtName: "main", migrate: true });
      assert.equal(state.schemaVersion, 4);
      assert.equal("version" in state, false);
      assert.equal(state.current.main, DEFAULT_STREAM);
    } finally {
      cleanup(fixture.root);
    }
  });


  it("migrates schema 3 stream bindings to schema 4 without pr metadata loss", () => {
    const fixture = makeWorkspaceFixture();
    try {
      writeStreamsState(fixture.workspaceDir, {
        schemaVersion: 3,
        streams: {
          [DEFAULT_STREAM]: {
            name: DEFAULT_STREAM,
            createdAt: "2024-01-01T00:00:00.000Z",
            remote: "origin",
            remoteBranch: "main",
            lastPushedTip: "deadbeef",
          },
        },
        current: { main: DEFAULT_STREAM },
      });

      assert.throws(() => readStreams(fixture.workspaceDir, { wtName: "main" }), isDoctorRepairError);

      const state = readStreams(fixture.workspaceDir, { wtName: "main", migrate: true });
      assert.equal(state.schemaVersion, 4);
      assert.equal(state.streams[DEFAULT_STREAM]?.remote, "origin");
      assert.equal(state.streams[DEFAULT_STREAM]?.remoteBranch, "main");
      assert.equal(state.streams[DEFAULT_STREAM]?.lastPushedTip, "deadbeef");
      assert.equal("pr" in state.streams[DEFAULT_STREAM]!, false);
    } finally {
      cleanup(fixture.root);
    }
  });
});
