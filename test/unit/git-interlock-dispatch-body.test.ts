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

test("managed hook body text blocks, delegates, and guards recursion", () => {
  const body = hookBody("commit", "sd submit");
  assert.match(body, /soda\.gitInterlock\.allow/);
  assert.match(body, /prior_hook_path="\$hook_path\.old"/);
  assert.match(body, /guard_path="\$hook_dir\/\.dispatching-\$\(basename "\$hook_path"\)"/);
  assert.match(body, /managed hook recursion detected/);
  assert.match(body, /raw git commit blocked in this sd-powered repo/);
  assert.match(body, /Use "sd submit" instead\./);
  assert.match(body, /\.developer-disabled|\.disabled/);
});

test("managed hook body guards recursion under real sh", () => {
  const tempDir = mkdtempSync(path.join(tmpdir(), "git-interlock-dispatch-"));
  const hookPath = createHookScript(tempDir);
  const gitFixtureDir = path.join(tempDir, "git-fixture");
  const gitAllowMarkerPath = path.join(gitFixtureDir, "allow");
  const repoRoot = path.join(tempDir, "repo");
  const recurseLogPath = path.join(tempDir, "recurse.log");
  const recurseStdinPath = path.join(tempDir, "recurse.stdin.txt");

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
    writeFileSync(gitAllowMarkerPath, "true", "utf8");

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
