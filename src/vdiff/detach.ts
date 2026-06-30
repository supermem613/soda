import type { Readable } from "node:stream";
import { productionHost, type PlatformHost } from "../platform/host.js";
import { spawnDetached } from "../platform/proc.js";
import type { SdGlobalOpts } from "../domain/types.js";

// The argv marker the parent appends when it re-spawns itself to serve. Stripped
// in preprocessArgv into globals.vdiffDetachWorker, so the worker serves instead
// of detaching again. Underscored and undocumented: it is not a user surface.
export const VDIFF_DETACH_WORKER_FLAG = "--__vdiff-detach-worker";

interface RelayChild {
  stdout: Readable | null;
  stderr: Readable | null;
  unref(): void;
  on(event: "exit", listener: (code: number | null) => void): unknown;
  on(event: "error", listener: (err: Error) => void): unknown;
}

function parseEnvelope(text: string): { ok?: unknown } | null {
  const trimmed = text.trim();
  if (!trimmed) {
    return null;
  }
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    return parsed && typeof parsed === "object" ? (parsed as { ok?: unknown }) : null;
  } catch {
    return null;
  }
}

/**
 * Relay the detached serving worker's single result envelope to this terminal,
 * then release the worker so this process can exit and hand the prompt back. On
 * success the worker prints its envelope and keeps serving in the background; on
 * a startup error it prints the error envelope and exits, and we mirror that
 * failure. Exported and structurally typed so the relay is unit-tested with a
 * fake child instead of a real subprocess.
 */
export function relayVdiffWorkerHandshake(child: RelayChild, io: PlatformHost): Promise<void> {
  return new Promise((resolve) => {
    let stdout = "";
    let stderr = "";
    let settled = false;
    const settle = (): void => {
      if (settled) {
        return;
      }
      settled = true;
      child.stdout?.destroy();
      child.stderr?.destroy();
      child.unref();
      resolve();
    };
    child.stdout?.on("data", (chunk: Buffer | string) => {
      stdout += chunk.toString();
      if (parseEnvelope(stdout)) {
        io.out(stdout);
        if (stderr) {
          io.err(stderr);
        }
        if (parseEnvelope(stdout)?.ok === false) {
          io.setExitCode(1);
        }
        settle();
      }
    });
    child.stderr?.on("data", (chunk: Buffer | string) => {
      stderr += chunk.toString();
    });
    child.on("exit", (code: number | null) => {
      if (settled) {
        return;
      }
      if (stdout) {
        io.out(stdout);
      }
      if (stderr) {
        io.err(stderr);
      }
      const exitCode = typeof code === "number" ? code : 1;
      io.setExitCode(exitCode !== 0 ? exitCode : stdout ? 0 : 1);
      settle();
    });
    child.on("error", (err: Error) => {
      if (settled) {
        return;
      }
      io.err(`soda: could not start the vdiff window process: ${err.message}\n`);
      io.setExitCode(1);
      settle();
    });
  });
}

/**
 * Re-spawn this exact `sd vdiff` invocation as a detached worker that owns the
 * HTTP server and browser window, relay its result envelope, then return so the
 * command exits and the terminal is free while the window lives on.
 */
export async function spawnDetachedVdiffWorker(globals: SdGlobalOpts): Promise<void> {
  const io = globals.host ?? productionHost;
  const child = spawnDetached(process.execPath, [...process.argv.slice(1), VDIFF_DETACH_WORKER_FLAG]);
  await relayVdiffWorkerHandshake(child, io);
}
