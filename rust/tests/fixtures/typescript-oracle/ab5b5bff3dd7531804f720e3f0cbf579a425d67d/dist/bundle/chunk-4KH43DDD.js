import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);

// src/errors.ts
var SodaError = class extends Error {
  hint;
  exitCode;
  sdMessage;
  detail;
  // Machine-readable failure code mirrored into the journal end-record by
  // journalErrorMeta. Recovery tooling keys on it (e.g. recoveryScan matches
  // error.code === "ECOMPROMISED"), so lock and other structured failures must
  // carry the same code the underlying error would have exposed.
  code;
  constructor(opts) {
    super(opts.sdMessage);
    this.name = "SodaError";
    this.sdMessage = opts.sdMessage;
    this.hint = opts.hint;
    this.exitCode = opts.exitCode ?? 1;
    this.detail = opts.detail;
    this.code = opts.code;
    if (opts.cause !== void 0) {
      /* SAFETY: asserted as { cause?: unknown }. */
      this.cause = opts.cause;
    }
  }
};
function notInRepo(cwd) {
  return new SodaError({
    sdMessage: `${cwd} - not in a git repository.`,
    hint: "Run sd from inside a git repository (or one of its subdirectories)."
  });
}
function notInitialized(repoRoot) {
  return new SodaError({
    sdMessage: `${repoRoot} - not a soda workspace.`,
    hint: "Run `sd init` to initialize soda in this repository."
  });
}
function fileNotOpened(path) {
  return new SodaError({
    sdMessage: `${path} - file(s) not opened on this client.`
  });
}
function fileAlreadyOpened(path, action, cl) {
  return new SodaError({
    sdMessage: `${path} - already opened for ${action} in change ${cl}.`
  });
}
function invalidPendingClName(cl) {
  return new SodaError({
    sdMessage: `soda: "${cl}" is not a valid pending changelist name.`,
    hint: "Use 'default', an auto CL like a1b2.3, or a name like fix-auth. A bare commit sha can't name a pending CL."
  });
}

export {
  SodaError,
  notInRepo,
  notInitialized,
  fileNotOpened,
  fileAlreadyOpened,
  invalidPendingClName
};
