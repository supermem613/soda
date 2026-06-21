import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream, mutateStreams } from "../sidecar/streams.js";
import { invalidPendingClName } from "../errors.js";
import { isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd stream [<name>] — manage hidden, named lines of work (Phase A).
 *
 * Bare `sd stream` lists the repo's streams, marking the one this worktree is
 * currently on. `sd stream <name>` creates the stream if it does not exist and
 * switches this worktree onto it. Streams are sidecar-only in this slice:
 * state lives in `.sd/streams.json`; HEAD and submit are not yet wired to
 * streams.
 */
export function registerStream(globals: SdGlobalOpts) {
  return async (name: string | undefined) => {
    return runCommand("stream", globals, async (ctx) => {
      if (name !== undefined) {
        if (!isValidPendingClName(name)) {
          throw invalidPendingClName(name);
        }
        await mutateStreams(ctx.sidecarDir, (state) => {
          if (!state.streams[name]) {
            state.streams[name] = { name, createdAt: new Date().toISOString() };
          }
          state.current[ctx.wtName] = name;
        });
        const rs = new ResultSet("stream");
        rs.addRecord(
          [
            { tag: "name", value: name },
            { tag: "current", value: true },
            { tag: "action", value: "switched" },
          ],
          `Now on stream ${name}.`,
        );
        return rs;
      }

      const state = readStreams(ctx.sidecarDir);
      const current = currentStream(state, ctx.wtName);
      const rs = new ResultSet("stream");
      const names = Object.keys(state.streams).sort((a, b) =>
        a === current ? -1 : b === current ? 1 : a < b ? -1 : a > b ? 1 : 0,
      );
      for (const streamName of names) {
        const isCurrent = streamName === current;
        rs.addRecord(
          [
            { tag: "name", value: streamName },
            { tag: "current", value: isCurrent },
          ],
          `${isCurrent ? "* " : "  "}${streamName}`,
        );
      }
      return rs;
    });
  };
}
