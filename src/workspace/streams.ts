import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir, streamsPath } from "./paths.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { Stream, StreamsState } from "../domain/types.js";

const STREAMS_SCHEMA_VERSION = 3 as const;

function createStream(name = DEFAULT_STREAM): Stream {
  return {
    name,
    createdAt: new Date(0).toISOString(),
    remote: undefined,
    remoteBranch: undefined,
    lastPushedTip: undefined,
  };
}

function emptyStreams(wtName?: string): StreamsState {
  return {
    schemaVersion: STREAMS_SCHEMA_VERSION,
    streams: { [DEFAULT_STREAM]: createStream(DEFAULT_STREAM) },
    current: wtName ? { [wtName]: DEFAULT_STREAM } : {},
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
 * The current stream store schema is explicit and fail-loud: older stores are
 * rejected rather than silently reinterpreted, because the new schema requires
 * explicit per-worktree current bindings and the default stream is a first-class
 * stream.
 */
export function readStreams(workspaceDir: string): StreamsState {
  const p = streamsPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return emptyStreams();
  }
  let parsed: Partial<StreamsState> & { version?: number; schemaVersion?: number };
  try {
    parsed = JSON.parse(fs.readFileSync(p, "utf8")) as Partial<StreamsState> & { version?: number; schemaVersion?: number };
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${(err as Error).message}). ` +
        `Restore from backup or delete it manually to reset; soda will not silently overwrite it.`,
    );
  }
  const loadedSchemaVersion = parsed.schemaVersion ?? parsed.version;
  if (loadedSchemaVersion !== STREAMS_SCHEMA_VERSION) {
    throw new Error(
      `workspace file ${p} is version ${loadedSchemaVersion ?? "unknown"}, but this soda speaks version ${STREAMS_SCHEMA_VERSION}. ` +
        `Upgrade soda; it will not silently drop stream bindings it cannot read.`,
    );
  }
  const state = parsed as StreamsState;
  state.streams = state.streams ?? {};
  state.current = state.current ?? {};
  if (!state.streams[DEFAULT_STREAM]) {
    state.streams[DEFAULT_STREAM] = createStream(DEFAULT_STREAM);
  }
  return state;
}

/** The active stream for a worktree; an explicit current binding is required. */
export function currentStream(state: StreamsState, wtName: string): string {
  const streamName = state.current[wtName];
  if (streamName === undefined) {
    throw new Error(
      `workspace stream current binding for worktree ${wtName} is missing; schema ${state.schemaVersion} requires an explicit current entry`,
    );
  }
  return streamName;
}

export async function mutateStreams(
  workspaceDir: string,
  fn: (state: StreamsState) => StreamsState | void,
): Promise<StreamsState> {
  return withLock(workspaceDir, async () => {
    const cur = readStreams(workspaceDir);
    const next = fn(cur) ?? cur;
    next.schemaVersion = STREAMS_SCHEMA_VERSION;
    writeJsonAtomic(streamsPath(workspaceDir), next);
    return next;
  });
}

export function recordTipHistory(stream: Stream, op: string, newTip: string, oldTip: string | null | undefined = stream.tip): void {
  const history = stream.tipHistory ?? [];
  history.push({ at: new Date().toISOString(), op, oldTip: oldTip ?? null, newTip });
  stream.tipHistory = history.slice(-25);
}
