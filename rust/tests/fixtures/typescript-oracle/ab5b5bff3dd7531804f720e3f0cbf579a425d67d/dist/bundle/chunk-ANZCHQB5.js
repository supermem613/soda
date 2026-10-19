import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  SodaError
} from "./chunk-4KH43DDD.js";

// src/commands/pathPolicy.ts
import path from "node:path";
function invocationWorkingDir(globals) {
  return globals.workingDir ?? process.cwd();
}
function resolveFilesystemArtifactPath(workingDir, userPath) {
  return path.resolve(workingDir, userPath);
}
function resolveRepoWorktreePath(workingDir, userPath) {
  return path.resolve(workingDir, userPath);
}
function assertConcreteRepoFileArg(command, value) {
  if (!isRepoFileSetSelector(value)) {
    return;
  }
  throw new SodaError({
    sdMessage: `soda: ${command} needs one concrete file; selectors such as ".", "...", "*" and "?" are not accepted.`,
    hint: "Pass a concrete repo file path. Use set-oriented commands such as files, diff, or chunks when you need selectors."
  });
}
function isRepoFileSetSelector(value) {
  const normalized = value.replace(/\\/g, "/");
  return normalized === "." || normalized === "..." || normalized.includes("*") || normalized.includes("?") || normalized.endsWith("/...");
}

export {
  invocationWorkingDir,
  resolveFilesystemArtifactPath,
  resolveRepoWorktreePath,
  assertConcreteRepoFileArg
};
