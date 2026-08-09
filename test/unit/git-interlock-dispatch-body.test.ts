import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";

import { hookBody } from "../../src/git/interlock.js";
import { realRunCheck, type CommandResult } from "../../src/platform/proc.js";

function makeExecutable(filePath: string, content: string): void {
  writeFileSync(filePath, content, "utf8");
  chmodSync(filePath, 0o755);
}

function createHookScript(tempDir: string): string {
  const hookPath = path.join(tempDir, "pre-commit");
  makeExecutable(hookPath, hookBody("commit", "sd submit"));
  return hookPath;
}

function createStubPriorHook(tempDir: string, hookPath: string, options: { recurse: boolean; exitCode: number; logPath: string; stdinPath: string }): string {
  const priorHookPath = path.join(tempDir, "pre-commit.old");
  const content = [
    "#!/bin/sh",
    "set -eu",
    `log_file=${JSON.stringify(options.logPath)}`,
    `stdin_file=${JSON.stringify(options.stdinPath)}`,
    `hook_path=${JSON.stringify(hookPath)}`,
    "printf '%s\\n' \"$0\" \"$@\" >> \"$log_file\"",
    "cat > \"$stdin_file\"",
    options.recurse
      ? [
        '"$hook_path" "$@"',
        "exit $?",
      ].join("\n")
      : "",
    `exit ${options.exitCode}`,
  ].filter(Boolean).join("\n");
  makeExecutable(priorHookPath, content);
  return priorHookPath;
}

function shPath(filePath: string): string {
  return filePath.replace(/\\/g, "/");
}

function shFixturePath(filePath: string): string {
  return shPath(filePath).replace(/^([A-Za-z]):\//, (_, drive: string) => `/${drive.toLowerCase()}/`);
}

function shQuote(value: string): string {
  return `'${shPath(value).replace(/'/g, "'\\''")}'`;
}

function resolveShExecutable(): string {
  const candidates = [
    "C:\\Program Files\\Git\\bin\\sh.exe",
    "C:\\Program Files\\Git\\usr\\bin\\sh.exe",
    "C:\\Program Files (x86)\\Git\\bin\\sh.exe",
    "C:\\Program Files (x86)\\Git\\usr\\bin\\sh.exe",
  ];
  return candidates.find((candidate) => existsSync(candidate)) ?? "sh";
}

function runHookScript(hookPath: string, cwd: string, input: string, args: string[] = []): CommandResult {
  const inputPath = path.join(path.dirname(hookPath), `stdin-${Math.random().toString(16).slice(2)}.txt`);
  writeFileSync(inputPath, input, "utf8");
  const gitFixtureDir = shFixturePath(path.join(path.dirname(hookPath), "git-fixture"));
  return realRunCheck(resolveShExecutable(), ["-c", `PATH=${gitFixtureDir}:$PATH ${shQuote(hookPath)} "$@" < ${shQuote(inputPath)}`, "hook-runner", ...args], cwd);
}

test("managed hook body delegates only when allowed and guards recursion", () => {
  const tempDir = mkdtempSync(path.join(tmpdir(), "git-interlock-dispatch-"));
  const hookPath = createHookScript(tempDir);
  const gitFixtureDir = path.join(tempDir, "git-fixture");
  const gitAllowMarkerPath = path.join(gitFixtureDir, "allow");
  const repoRoot = path.join(tempDir, "repo");
  const priorLogPath = path.join(tempDir, "prior.log");
  const stdinPath = path.join(tempDir, "stdin.txt");

  try {
    mkdirSync(gitFixtureDir, { recursive: true });
    makeExecutable(path.join(gitFixtureDir, "git"), [
      "#!/bin/sh",
      `if [ "$1" = "config" ] && [ "$2" = "--bool" ] && [ "$3" = "--get" ] && [ "$4" = "soda.gitInterlock.allow" ]; then`,
      `  if [ -f ${shQuote(gitAllowMarkerPath)} ]; then`,
      "    printf '%s\\n' true",
      "  fi",
      "  exit 0",
      "fi",
      "printf '%s\\n' \"unexpected git arguments: $*\" >&2",
      "exit 2",
    ].join("\n"));
    mkdirSync(repoRoot, { recursive: true });

    const notAllowed = runHookScript(hookPath, repoRoot, "blocked-payload", ["alpha", "beta"]);
    assert.equal(notAllowed.status, 1, `raw git should be blocked, got ${String(notAllowed.status)}\n${notAllowed.stderr}`);
    assert.equal(existsSync(priorLogPath), false, "expected no prior hook delegation");

    writeFileSync(gitAllowMarkerPath, "true", "utf8");

    const priorHookPath = createStubPriorHook(tempDir, hookPath, { recurse: false, exitCode: 7, logPath: priorLogPath, stdinPath });
    const delegated = runHookScript(hookPath, repoRoot, "allowed-payload", ["gamma", "delta"]);
    assert.equal(delegated.status, 7, `allowed hook should delegate and preserve exit status, got ${String(delegated.status)}\n${delegated.stderr}`);
    const delegatedLog = readFileSync(priorLogPath, "utf8").trim().split("\n");
    assert.equal(delegatedLog.length, 3, delegatedLog.join("\n"));
    assert.equal(delegatedLog[0], shPath(priorHookPath), delegatedLog.join("\n"));
    assert.deepEqual(delegatedLog.slice(1), ["gamma", "delta"], delegatedLog.join("\n"));
    assert.equal(readFileSync(stdinPath, "utf8"), "allowed-payload");

    const recurseLogPath = path.join(tempDir, "recurse.log");
    const recurseStdinPath = path.join(tempDir, "recurse.stdin.txt");
    createStubPriorHook(tempDir, hookPath, { recurse: true, exitCode: 7, logPath: recurseLogPath, stdinPath: recurseStdinPath });
    const recurseResult = runHookScript(hookPath, repoRoot, "reentry-payload", ["epsilon"]);
    assert.equal(recurseResult.status, 1, `recursion should be blocked, got ${String(recurseResult.status)}\n${recurseResult.stderr}`);
    const recurseLog = readFileSync(recurseLogPath, "utf8").trim().split("\n");
    assert.equal(recurseLog.length, 2, recurseLog.join("\n"));
    assert.equal(recurseLog[0], shPath(path.join(tempDir, "pre-commit.old")), recurseLog.join("\n"));
    assert.deepEqual(recurseLog.slice(1), ["epsilon"], recurseLog.join("\n"));
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});
