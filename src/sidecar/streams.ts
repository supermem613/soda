import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir, streamsPath } from "./paths.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { StreamsState } from "../domain/types.js";

function emptyStreams(): StreamsState {
  return {
    version: 1,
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
 */
export function readStreams(sidecarDir: string): StreamsState {
  const p = streamsPath(sidecarDir);
  if (!fs.existsSync(p)) {
    return emptyStreams();
  }
  let parsed: StreamsState;
  try {
    parsed = JSON.parse(fs.readFileSync(p, "utf8")) as StreamsState;
  } catch (err) {
    throw new Error(
      `sidecar file ${p} is corrupt (${(err as Error).message}). ` +
        `Restore from backup or delete it manually to reset; soda will not silently overwrite it.`,
    );
  }
  if (!parsed.streams[DEFAULT_STREAM]) {
    parsed.streams[DEFAULT_STREAM] = { name: DEFAULT_STREAM, createdAt: new Date(0).toISOString() };
  }
  return parsed;
}

/** The active stream for a worktree; absent pointer means the default stream. */
export function currentStream(state: StreamsState, wtName: string): string {
  return state.current[wtName] ?? DEFAULT_STREAM;
}

export async function mutateStreams(
  sidecarDir: string,
  fn: (state: StreamsState) => StreamsState | void,
): Promise<StreamsState> {
  return withLock(sidecarDir, async () => {
    const cur = readStreams(sidecarDir);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(streamsPath(sidecarDir), next);
    return next;
  });
}
