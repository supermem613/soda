import { appendFileSync } from "node:fs";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { isObjectOrNull, isRuntimeString } from "./runtime-type.mjs";

const TRACE_ENV = "SODA_TEST_DESCENDANT_GIT_TRACE";
const tracePath = process.env[TRACE_ENV];

function isGitCommand(command) {
  const normalized = String(command).replace(/\\/g, "/");
  const name = normalized.slice(normalized.lastIndexOf("/") + 1).toLowerCase();
  return name === "git" || name === "git.exe";
}

function shellArgv(command) {
  const argv = [];
  const pattern = /"([^"]*)"|'([^']*)'|([^\s]+)/g;
  for (let match = pattern.exec(command); match; match = pattern.exec(command)) {
    argv.push(match[1] ?? match[2] ?? match[3]);
  }
  return argv;
}

function isGitShellCommand(command) {
  const argv = shellArgv(String(command).trim());
  return argv.length > 0 && isGitCommand(argv[0]);
}

function byteCount(value) {
  if (value === null || value === undefined) {
    return 0;
  }
  if (isRuntimeString(value)) {
    return Buffer.byteLength(value);
  }
  if (Buffer.isBuffer(value)) {
    return value.length;
  }
  if (ArrayBuffer.isView(value)) {
    return value.byteLength;
  }
  return Buffer.byteLength(String(value));
}

function cwdFor(options) {
  const cwd = options && isObjectOrNull(options) ? options.cwd : undefined;
  return cwd === undefined ? process.cwd() : String(cwd);
}

function appendRecord(argv, cwd, status, stdoutBytes, stderrBytes, startedAt) {
  if (!tracePath) {
    return;
  }
  appendFileSync(
    tracePath,
    `${JSON.stringify({
      argv,
      cwd,
      status,
      stdoutBytes,
      stderrBytes,
      elapsedMs: performance.now() - startedAt,
    })}\n`,
    "utf8",
  );
}

function observeChild(child, argv, options, startedAt) {
  if (!child || !isGitCommand(argv[0])) {
    return child;
  }

  let stdoutBytes = 0;
  let stderrBytes = 0;
  if (child.stdout) {
    child.stdout.on("data", (chunk) => {
      stdoutBytes += byteCount(chunk);
    });
  }
  if (child.stderr) {
    child.stderr.on("data", (chunk) => {
      stderrBytes += byteCount(chunk);
    });
  }
  child.once("close", (status) => {
    appendRecord(
      argv,
      cwdFor(options),
      Number.isInteger(status) ? status : -1,
      stdoutBytes,
      stderrBytes,
      startedAt,
    );
  });
  return child;
}

function spawnArgv(command, args) {
  return [String(command), ...(Array.isArray(args) ? args.map((arg) => String(arg)) : [])];
}

function spawnOptions(args, options) {
  return Array.isArray(args) ? options : args;
}

function recordSync(argv, options, invoke) {
  const startedAt = performance.now();
  let result;
  try {
    result = invoke();
    return result;
  } catch (error) {
    appendRecord(
      argv,
      cwdFor(options),
      Number.isInteger(error?.status) ? error.status : -1,
      byteCount(error?.stdout),
      byteCount(error?.stderr),
      startedAt,
    );
    throw error;
  } finally {
    if (result !== undefined) {
      appendRecord(argv, cwdFor(options), 0, byteCount(result), 0, startedAt);
    }
  }
}

const originalSpawn = childProcess.spawn;
const originalSpawnSync = childProcess.spawnSync;
const originalExecFile = childProcess.execFile;
const originalExecFileSync = childProcess.execFileSync;
const originalExec = childProcess.exec;
const originalExecSync = childProcess.execSync;

childProcess.spawn = function patchedSpawn(command, args, options) {
  const startedAt = performance.now();
  const child = originalSpawn.apply(this, arguments);
  return observeChild(child, spawnArgv(command, args), spawnOptions(args, options), startedAt);
};

childProcess.spawnSync = function patchedSpawnSync(command, args, options) {
  const argv = spawnArgv(command, args);
  const resolvedOptions = spawnOptions(args, options);
  if (!isGitCommand(command)) {
    return originalSpawnSync.apply(this, arguments);
  }
  const startedAt = performance.now();
  const result = originalSpawnSync.apply(this, arguments);
  appendRecord(
    argv,
    cwdFor(resolvedOptions),
    Number.isInteger(result?.status) ? result.status : -1,
    byteCount(result?.stdout),
    byteCount(result?.stderr),
    startedAt,
  );
  return result;
};

childProcess.execFile = function patchedExecFile(file, args, options) {
  const startedAt = performance.now();
  const child = originalExecFile.apply(this, arguments);
  return observeChild(
    child,
    spawnArgv(file, args),
    spawnOptions(args, options),
    startedAt,
  );
};

childProcess.execFileSync = function patchedExecFileSync(file, args, options) {
  const argv = spawnArgv(file, args);
  const resolvedOptions = spawnOptions(args, options);
  if (!isGitCommand(file)) {
    return originalExecFileSync.apply(this, arguments);
  }
  return recordSync(
    argv,
    resolvedOptions,
    () => originalExecFileSync.apply(this, arguments),
  );
};

childProcess.exec = function patchedExec(command) {
  const startedAt = performance.now();
  const argv = shellArgv(command);
  const options = arguments[1] && isObjectOrNull(arguments[1]) ? arguments[1] : undefined;
  const child = originalExec.apply(this, arguments);
  return observeChild(child, argv, options, startedAt);
};

childProcess.execSync = function patchedExecSync(command, options) {
  const argv = shellArgv(command);
  if (!isGitShellCommand(command)) {
    return originalExecSync.apply(this, arguments);
  }
  return recordSync(
    argv,
    options,
    () => originalExecSync.apply(this, arguments),
  );
};

syncBuiltinESMExports();
