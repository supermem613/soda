// This seam lets tests drive process-like IO and exit behavior in-process without touching process globals directly.

import os from "node:os";

export interface PlatformHost {
  out(s: string): void;
  err(s: string): void;
  setExitCode(code: number): void;
  exit(code: number): never;
  homeDir(): string;
  // Current soft exit code. runCli returns this on normal completion so a
  // command that set a non-zero code without a hard exit still reports it.
  exitCode(): number;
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
  exitCode: () => (typeof process.exitCode === "number" ? process.exitCode : 0),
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
