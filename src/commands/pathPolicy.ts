import path from "node:path";
import { SodaError } from "../errors.js";

export const PATH_POLICY_FAMILY_NAMES = [
  "new-file-set",
  "opened-file-set",
  "tracked-file-set",
  "single-repo-file",
  "filesystem-artifact",
  "repo-worktree-path",
  "stream-name-alias",
  "identifier",
  "shelf-id",
] as const;

export type PathPolicyFamily = typeof PATH_POLICY_FAMILY_NAMES[number];

export interface PathPolicyFamilySpec {
  family: PathPolicyFamily;
  dotMeaning: string;
  ellipsisMeaning: string;
  bareDirectoryMeaning: string;
}

export interface CommandPathPolicy {
  command: string[];
  argument: string;
  family: PathPolicyFamily;
}

export function invocationWorkingDir(globals: { workingDir?: string | undefined }): string {
  return globals.workingDir ?? process.cwd();
}

export function resolveFilesystemArtifactPath(workingDir: string, userPath: string): string {
  return path.resolve(workingDir, userPath);
}

export function resolveRepoWorktreePath(workingDir: string, userPath: string): string {
  return path.resolve(workingDir, userPath);
}

export function assertConcreteRepoFileArg(command: string, value: string): void {
  if (!isRepoFileSetSelector(value)) {
    return;
  }
  throw new SodaError({
    sdMessage: `soda: ${command} needs one concrete file; selectors such as ".", "...", "*" and "?" are not accepted.`,
    hint: "Pass a concrete repo file path. Use set-oriented commands such as files, diff, or chunks when you need selectors.",
  });
}

function isRepoFileSetSelector(value: string): boolean {
  const normalized = value.replace(/\\/g, "/");
  return normalized === "." || normalized === "..." || normalized.includes("*") || normalized.includes("?") || normalized.endsWith("/...");
}

export const PATH_POLICY_FAMILIES = {
  "new-file-set": {
    family: "new-file-set",
    dotMeaning: "new files under the invocation working directory",
    ellipsisMeaning: "literal filesystem path segment, not a recursive selector",
    bareDirectoryMeaning: "accepted as a recursive directory selector for new files, including ignored files with -f",
  },
  "opened-file-set": {
    family: "opened-file-set",
    dotMeaning: "opened files under the invocation working directory",
    ellipsisMeaning: "opened files recursively under the invocation working directory",
    bareDirectoryMeaning: "rejected: a bare directory is not a selector, use dir/... to select the opened files under it",
  },
  "tracked-file-set": {
    family: "tracked-file-set",
    dotMeaning: "tracked files under the invocation working directory",
    ellipsisMeaning: "tracked files recursively under the invocation working directory",
    bareDirectoryMeaning: "accepted as a directory selector for tracked files under it",
  },
  "single-repo-file": {
    family: "single-repo-file",
    dotMeaning: "invalid because the command requires one concrete repo file",
    ellipsisMeaning: "invalid because the command requires one concrete repo file",
    bareDirectoryMeaning: "invalid because the command requires one concrete repo file",
  },
  "filesystem-artifact": {
    family: "filesystem-artifact",
    dotMeaning: "literal filesystem path resolved from the invocation working directory",
    ellipsisMeaning: "literal filesystem path segment, not a recursive selector",
    bareDirectoryMeaning: "literal path segment, not a directory selector",
  },
  "repo-worktree-path": {
    family: "repo-worktree-path",
    dotMeaning: "the invocation working directory",
    ellipsisMeaning: "literal filesystem path segment, not a recursive selector",
    bareDirectoryMeaning: "literal path segment, not a directory selector",
  },
  "stream-name-alias": {
    family: "stream-name-alias",
    dotMeaning: "the current stream",
    ellipsisMeaning: "literal stream name",
    bareDirectoryMeaning: "literal value, not a directory selector",
  },
  identifier: {
    family: "identifier",
    dotMeaning: "literal identifier",
    ellipsisMeaning: "literal identifier",
    bareDirectoryMeaning: "literal value, not a directory selector",
  },
  "shelf-id": {
    family: "shelf-id",
    dotMeaning: "literal shelf id",
    ellipsisMeaning: "literal shelf id",
    bareDirectoryMeaning: "literal value, not a directory selector",
  },
};

export const COMMAND_PATH_POLICIES: CommandPathPolicy[] = [
  { command: ["add"], argument: "paths", family: "new-file-set" },
  { command: ["schema"], argument: "path", family: "identifier" },
  { command: ["revert"], argument: "file", family: "opened-file-set" },
  { command: ["revert"], argument: "change", family: "identifier" },
  { command: ["assign"], argument: "files", family: "opened-file-set" },
  { command: ["chunk"], argument: "spec", family: "single-repo-file" },
  { command: ["chunks"], argument: "file", family: "opened-file-set" },
  { command: ["resolve"], argument: "file", family: "single-repo-file" },
  { command: ["merge"], argument: "stream", family: "stream-name-alias" },
  { command: ["stream", "create"], argument: "name", family: "identifier" },
  { command: ["stream", "switch"], argument: "name", family: "identifier" },
  { command: ["stream", "delete"], argument: "name", family: "identifier" },
  { command: ["diff"], argument: "files", family: "opened-file-set" },
  { command: ["diff"], argument: "-s", family: "stream-name-alias" },
  { command: ["vdiff"], argument: "-s", family: "stream-name-alias" },
  { command: ["vdiff"], argument: "-p", family: "filesystem-artifact" },
  { command: ["vdiff"], argument: "-o", family: "filesystem-artifact" },
  { command: ["reword"], argument: "commit-ish", family: "identifier" },
  { command: ["reword"], argument: "-c", family: "identifier" },
  { command: ["journal"], argument: "eventId", family: "identifier" },
  { command: ["journal"], argument: "-o", family: "filesystem-artifact" },
  { command: ["journal"], argument: "-i", family: "filesystem-artifact" },
  { command: ["init"], argument: "path", family: "repo-worktree-path" },
  { command: ["connect"], argument: "remote", family: "repo-worktree-path" },
  { command: ["connect"], argument: "path", family: "repo-worktree-path" },
  { command: ["clone"], argument: "remote", family: "repo-worktree-path" },
  { command: ["clone"], argument: "path", family: "repo-worktree-path" },
  { command: ["rewind"], argument: "path@rev", family: "tracked-file-set" },
  { command: ["change"], argument: "cl", family: "identifier" },
  { command: ["change"], argument: "-b", family: "identifier" },
  { command: ["change"], argument: "-a", family: "identifier" },
  { command: ["files"], argument: "patterns", family: "tracked-file-set" },
  { command: ["print"], argument: "files", family: "tracked-file-set" },
  { command: ["materialize"], argument: "path", family: "single-repo-file" },
  { command: ["materialize"], argument: "-c", family: "identifier" },
  { command: ["describe"], argument: "cls", family: "identifier" },
  { command: ["filelog"], argument: "files", family: "tracked-file-set" },
  { command: ["pack"], argument: "change", family: "identifier" },
  { command: ["pack"], argument: "-o", family: "filesystem-artifact" },
  { command: ["pack"], argument: "-p", family: "filesystem-artifact" },
  { command: ["apply"], argument: "file", family: "filesystem-artifact" },
  { command: ["apply"], argument: "-c", family: "identifier" },
  { command: ["recovery"], argument: "op", family: "identifier" },
  { command: ["recovery"], argument: "-o", family: "filesystem-artifact" },
  { command: ["recovery"], argument: "-i", family: "filesystem-artifact" },
  { command: ["sidequest"], argument: "op", family: "identifier" },
  { command: ["sidequest"], argument: "name", family: "identifier" },
  { command: ["sidequest"], argument: "-r", family: "repo-worktree-path" },
  { command: ["sidequest"], argument: "-o", family: "identifier" },
  { command: ["sidequest"], argument: "-t", family: "identifier" },
  { command: ["shelf", "save"], argument: "cl", family: "identifier" },
  { command: ["shelf", "show"], argument: "id", family: "shelf-id" },
  { command: ["shelf", "restore"], argument: "id", family: "shelf-id" },
  { command: ["shelf", "restore"], argument: "-c", family: "identifier" },
  { command: ["shelf", "delete"], argument: "id", family: "shelf-id" },
];
