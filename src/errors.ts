export class SodaError extends Error {
  readonly hint?: string;
  readonly exitCode: number;
  readonly sdMessage: string;

  constructor(opts: { sdMessage: string; hint?: string; exitCode?: number; cause?: unknown }) {
    super(opts.sdMessage);
    this.name = "SodaError";
    this.sdMessage = opts.sdMessage;
    this.hint = opts.hint;
    this.exitCode = opts.exitCode ?? 1;
    if (opts.cause !== undefined) {
      (this as { cause?: unknown }).cause = opts.cause;
    }
  }
}

export function notInRepo(cwd: string): SodaError {
  return new SodaError({
    sdMessage: `${cwd} - not in a git repository.`,
    hint: "Run sd from inside a git repository (or one of its subdirectories).",
  });
}

export function fileNotOpened(depotPath: string): SodaError {
  return new SodaError({
    sdMessage: `${depotPath} - file(s) not opened on this client.`,
  });
}

export function fileAlreadyOpened(depotPath: string, action: string, cl: string): SodaError {
  return new SodaError({
    sdMessage: `${depotPath} - already opened for ${action} in change ${cl}.`,
  });
}

export function unknownChangelist(cl: string): SodaError {
  return new SodaError({
    sdMessage: `Change ${cl} unknown.`,
  });
}

export function commandNotImplemented(cmd: string, suggestion?: string): SodaError {
  return new SodaError({
    sdMessage: `soda: ${cmd} not implemented in this release.`,
    hint: suggestion,
    exitCode: 1,
  });
}
