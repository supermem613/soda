export class SodaError extends Error {
  readonly hint?: string;
  readonly exitCode: number;
  readonly sdMessage: string;
  readonly detail?: unknown;
  // Machine-readable failure code mirrored into the journal end-record by
  // journalErrorMeta. Recovery tooling keys on it (e.g. recoveryScan matches
  // error.code === "ECOMPROMISED"), so lock and other structured failures must
  // carry the same code the underlying error would have exposed.
  readonly code?: string;

  constructor(opts: {
    sdMessage: string;
    hint?: string;
    exitCode?: number;
    cause?: unknown;
    detail?: unknown;
    code?: string;
  }) {
    super(opts.sdMessage);
    this.name = "SodaError";
    this.sdMessage = opts.sdMessage;
    this.hint = opts.hint;
    this.exitCode = opts.exitCode ?? 1;
    this.detail = opts.detail;
    this.code = opts.code;
    if (opts.cause !== undefined) {
      (/* SAFETY: asserted as { cause?: unknown }. */ this as { cause?: unknown }).cause = opts.cause;
    }
  }
}

export function notInRepo(cwd: string): SodaError {
  return new SodaError({
    sdMessage: `${cwd} - not in a git repository.`,
    hint: "Run sd from inside a git repository (or one of its subdirectories).",
  });
}

export function notInitialized(repoRoot: string): SodaError {
  return new SodaError({
    sdMessage: `${repoRoot} - not a soda workspace.`,
    hint: "Run `sd init` to initialize soda in this repository.",
  });
}

export function fileNotOpened(path: string): SodaError {
  return new SodaError({
    sdMessage: `${path} - file(s) not opened on this client.`,
  });
}

export function fileAlreadyOpened(path: string, action: string, cl: string): SodaError {
  return new SodaError({
    sdMessage: `${path} - already opened for ${action} in change ${cl}.`,
  });
}

export function unknownChangelist(cl: string): SodaError {
  return new SodaError({
    sdMessage: `Change ${cl} unknown.`,
  });
}

export function invalidPendingClName(cl: string): SodaError {
  return new SodaError({
    sdMessage: `soda: "${cl}" is not a valid pending changelist name.`,
    hint: "Use 'default', an auto CL like a1b2.3, or a name like fix-auth. A bare commit sha can't name a pending CL.",
  });
}
