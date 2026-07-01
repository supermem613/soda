import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir, streamsPath } from "./paths.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { Stream, StreamsState, StreamsStateFile } from "../domain/types.js";

const STREAMS_VERSION = 2 as const;

function emptyStreams(): StreamsState {
  return {
    version: STREAMS_VERSION,
    streams: { [DEFAULT_STREAM]: { name: DEFAULT_STREAM, createdAt: new Date(0).toISOString() } },
    current: {},
  };
}

function writeJsonAtomic(p: string, value: unknown): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

/**
 * Read the stream registry. The `default` stream is always present, even on a
 * fresh repo whose `streams.json` does not yet exist. Stream state is user-owned
 * intent, so a corrupt file fails loud rather than silently resetting.
 *
 * Versioned and fail-loud: a v1 file (pre stream<->branch bindings) migrates to
 * v2 in place on the next write; an unknown future version is rejected rather
 * than silently dropped, because it may hold bindings this soda cannot honor.
 */
export function readStreams(workspaceDir: string): StreamsState {
  const p = streamsPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return emptyStreams();
  }
  let parsed: StreamsStateFile;
  try {
    parsed = JSON.parse(fs.readFileSync(p, "utf8")) as StreamsStateFile;
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${(err as Error).message}). ` +
        `Restore from backup or delete it manually to reset; soda will not silently overwrite it.`,
    );
  }
  if (parsed.version === undefined && typeof parsed.schemaVersion === "number") {
    parsed.version = STREAMS_VERSION;
  }
  // v1 had no bindings; the fields are additive, so migration is a version bump.
  if (parsed.version === 1) {
    parsed.version = STREAMS_VERSION;
  }
  if (parsed.version !== STREAMS_VERSION) {
    throw new Error(
      `workspace file ${p} is version ${parsed.version ?? "undefined"}, but this soda speaks version ${STREAMS_VERSION}. ` +
        `Upgrade soda; it will not silently drop stream bindings it cannot read.`,
    );
  }
  if (!parsed.streams[DEFAULT_STREAM]) {
    parsed.streams[DEFAULT_STREAM] = { name: DEFAULT_STREAM, createdAt: new Date(0).toISOString() };
  }
  return parsed as StreamsState;
}

/** The active stream for a worktree; absent pointer means the default stream. */
export function currentStream(state: StreamsState, wtName: string): string {
  return state.current[wtName] ?? DEFAULT_STREAM;
}

export async function mutateStreams(
  workspaceDir: string,
  fn: (state: StreamsState) => StreamsState | void,
): Promise<StreamsState> {
  return withLock(workspaceDir, async () => {
    const cur = readStreams(workspaceDir);
    const next = fn(cur) ?? cur;
    next.version = STREAMS_VERSION;
    writeJsonAtomic(streamsPath(workspaceDir), next);
    return next;
  });
}

export function recordTipHistory(stream: Stream, op: string, newTip: string, oldTip: string | null | undefined = stream.tip): void {
  const history = stream.tipHistory ?? [];
  history.push({ at: new Date().toISOString(), op, oldTip: oldTip ?? null, newTip });
  stream.tipHistory = history.slice(-25);
}
