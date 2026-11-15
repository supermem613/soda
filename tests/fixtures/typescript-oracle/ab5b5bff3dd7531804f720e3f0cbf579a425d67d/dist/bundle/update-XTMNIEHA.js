import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  findSodaRoot,
  moduleDir
} from "./chunk-WRK4INEN.js";
import {
  createProgressRenderer
} from "./chunk-GYBH2HJU.js";
import {
  runGitRaw,
  runNpm
} from "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  formatRawError,
  successEnvelope
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/commands/update.ts
import { join } from "node:path";
function defaultIsGitRepo(dir) {
  return fs.existsSync(join(dir, ".git"));
}
function repoRootFromModule() {
  return findSodaRoot(moduleDir(import.meta.url));
}
function requireCommandOk(result, label) {
  const status = result.status ?? 0;
  if (status === 0) {
    return;
  }
  const detail = (result.stderr || result.stdout || `exit ${status}`).trim();
  throw new Error(`${label} failed: ${detail}`);
}
async function defaultExecCommand(command, args, cwd) {
  if (command === "git") {
    const r = runGitRaw(args, { cwd });
    return { status: r.status, stdout: r.stdout.toString("utf8"), stderr: r.stderr };
  }
  if (command === "npm") {
    const r = runNpm(args, cwd);
    return { status: r.status, stdout: r.stdout, stderr: r.stderr };
  }
  throw new Error(`Unsupported command: ${command}`);
}
async function currentRevision(execCommand, repoRoot) {
  const result = await execCommand("git", ["rev-parse", "HEAD"], repoRoot);
  requireCommandOk(result, "git rev-parse HEAD");
  return result.stdout.trim() || null;
}
function gitPullMadeNoChanges(output) {
  return /already up[- ]to[- ]date\.?/i.test(output);
}
function emitUpdateProgress(onProgress, phase, message) {
  onProgress?.({ command: "update", phase, message });
}
async function runSelfUpdate(deps = {}) {
  const repoRoot = deps.repoRoot ?? repoRootFromModule();
  const isGitRepo = deps.isGitRepo ?? defaultIsGitRepo;
  const execCommand = deps.execCommand ?? defaultExecCommand;
  const onProgress = deps.onProgress;
  if (!isGitRepo(repoRoot)) {
    throw new Error("Soda install directory is not a git repo. Reinstall by cloning the repository, then run npm install and npm link.");
  }
  const beforeRevision = await currentRevision(execCommand, repoRoot);
  emitUpdateProgress(onProgress, "fetch", "pulling latest soda");
  const pull = await execCommand("git", ["pull", "--ff-only"], repoRoot);
  requireCommandOk(pull, "git pull");
  const afterRevision = await currentRevision(execCommand, repoRoot);
  const alreadyUpToDate = beforeRevision === afterRevision;
  if (alreadyUpToDate) {
    return {
      repoRoot,
      beforeRevision,
      afterRevision,
      pulled: false,
      alreadyUpToDate: true,
      installed: false,
      built: false
    };
  }
  emitUpdateProgress(onProgress, "install", "installing dependencies");
  const install = await execCommand("npm", ["install", "--no-audit", "--no-fund"], repoRoot);
  requireCommandOk(install, "npm install");
  emitUpdateProgress(onProgress, "build", "building soda");
  const build = await execCommand("npm", ["run", "build"], repoRoot);
  requireCommandOk(build, "npm run build");
  return {
    repoRoot,
    beforeRevision,
    afterRevision,
    pulled: true,
    alreadyUpToDate: false,
    installed: true,
    built: true
  };
}
async function updateCommand(deps = {}) {
  const renderer = createProgressRenderer({
    err: process.stderr,
    isTTY: process.stderr.isTTY,
    columns: process.stderr.columns
  });
  try {
    const result = await runSelfUpdate({
      ...deps,
      onProgress: (event) => {
        deps.onProgress?.(event);
        renderer.emit(event);
      }
    });
    process.stdout.write(successEnvelope("update", result));
  } catch (err) {
    const hint = err instanceof Error ? err.message : String(err);
    process.stdout.write(formatRawError("update", "UPDATE_FAILED", hint));
    process.exitCode = 1;
  } finally {
    renderer.done();
  }
}
export {
  gitPullMadeNoChanges,
  runSelfUpdate,
  updateCommand
};
