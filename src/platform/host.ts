// This seam lets tests drive process-like IO and exit behavior in-process without touching process globals directly.

import os from "node:os";
import { isRuntimeNumber } from "../domain/runtime-type.js";

export interface PlatformHost {
  out(s: string): void;
  err(s: string): void;
  setExitCode(code: number): void;
  exit(code: number): never;
  homeDir(): string;
  // Current soft exit code. runCli returns this on normal completion so a
  // command that set a non-zero code without a hard exit still reports it.
  exitCode(): number;
  // Backpressure hook for streamed output. Returns a promise when the sink is
  // saturated and null otherwise. Without it, rendering a several-hundred-
  // megabyte envelope in fragments piles every fragment into the stdout write
  // queue, which costs more memory than the single string it replaced. Hosts
  // that buffer in memory have no sink to wait on and may omit it.
  outBackpressure?(): Promise<void> | null;
}

export class ExitSignal extends Error {
  constructor(public readonly code: number) {
    super(`exit:${code}`);
    this.name = "ExitSignal";
  }
}

export const productionHost: PlatformHost = {
  out: (s) => {
    process.stdout.write(s);
  },
  err: (s) => {
    process.stderr.write(s);
  },
  setExitCode: (code) => {
    process.exitCode = code;
  },
  exit: (code) => process.exit(code),
  homeDir: () => os.homedir(),
  exitCode: () => (isRuntimeNumber(process.exitCode) ? process.exitCode : 0),
  outBackpressure: () => {
    if (!process.stdout.writableNeedDrain) {
      return null;
    }
    return new Promise((resolve) => {
      process.stdout.once("drain", resolve);
    });
  },
};

export interface CaptureHost {
  host: PlatformHost;
  stdout(): string;
  stderr(): string;
  exitCode(): number;
}

export function makeCaptureHost(opts: { homeDir: string }): CaptureHost {
  let stdoutText = "";
  let stderrText = "";
  let capturedExitCode = 0;

  const host: PlatformHost = {
    out: (s) => {
      stdoutText += s;
    },
    err: (s) => {
      stderrText += s;
    },
    setExitCode: (code) => {
      capturedExitCode = code;
    },
    exit: (code) => {
      throw new ExitSignal(code);
    },
    homeDir: () => opts.homeDir,
    exitCode: () => capturedExitCode,
  };

  return {
    host,
    stdout: () => stdoutText,
    stderr: () => stderrText,
    exitCode: () => capturedExitCode,
  };
}

/**
 * Wrap a host so stdout is buffered instead of written, while stderr, exit, and
 * home resolution still delegate to the base host. A command uses this when it
 * must rewrite its own envelope after the fact, for example to attach lifecycle
 * hook results that are only known once the command body has finished.
 */
type CreateCapturingHostResultContract = { host: PlatformHost; output: () => string };
export function createCapturingHost(base: PlatformHost): CreateCapturingHostResultContract {
  let captured = "";
  return {
    host: {
      out: (s) => {
        captured += s;
      },
      err: (s) => base.err(s),
      setExitCode: (code) => base.setExitCode(code),
      exit: (code) => {
        base.setExitCode(code);
        throw new ExitSignal(code);
      },
      homeDir: () => base.homeDir(),
      exitCode: () => base.exitCode(),
      outBackpressure: () => base.outBackpressure?.() ?? null,
    },
    output: () => captured,
  };
}
