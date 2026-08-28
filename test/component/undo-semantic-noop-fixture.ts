import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";

import { fs } from "../../src/platform/hostFs.js";
import {
  createUndoCleanupFixture,
  snapshotDirectoryNames,
  type UndoCleanupFixture,
} from "./undo-provisional-cleanup-fixture.js";

export interface UndoSemanticNoopFixture extends UndoCleanupFixture {
  streamsPath: string;
}

export function createUndoSemanticNoopFixture(): UndoSemanticNoopFixture {
  const fixture = createUndoCleanupFixture();
  const streamsPath = path.join(fixture.workspaceDir, "streams.json");
  writeStreams(streamsPath, {
    schemaVersion: 4,
    streams: {
      default: {
        name: "default",
        createdAt: "2026-01-01T00:00:00.000Z",
        updatedAt: "2026-01-01T00:00:00.000Z",
      },
    },
    current: { main: "default" },
  });
  return { ...fixture, streamsPath };
}

export function rewriteStreamTimestamps(fixture: UndoSemanticNoopFixture): void {
  const streams = /* SAFETY: asserted as { streams: { default: JsonObject }; }. */ JSON.parse(fs.readFileSync(fixture.streamsPath, "utf8")) as {
    streams: { default: JsonObject };
  };
  streams.streams.default.createdAt = "2026-02-01T00:00:00.000Z";
  streams.streams.default.updatedAt = "2026-02-01T00:00:00.000Z";
  writeStreams(fixture.streamsPath, streams);
}

export function changeStreamContent(fixture: UndoSemanticNoopFixture): void {
  const streams = /* SAFETY: asserted as { streams: { default: JsonObject }; }. */ JSON.parse(fs.readFileSync(fixture.streamsPath, "utf8")) as {
    streams: { default: JsonObject };
  };
  streams.streams.default.remote = "origin";
  writeStreams(fixture.streamsPath, streams);
}

export function snapshotNames(fixture: UndoSemanticNoopFixture): string[] {
  return snapshotDirectoryNames(fixture);
}

function writeStreams<TUnparsed>(file: string, value: TUnparsed): void {
  fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`, "utf8");
}
