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

function createStubPriorHook(
  tempDir: string,
  hookPath: string,
  options: { recurse: boolean; exitCode: number; logPath: string; stdinPath: string; name: string },
): string {
  const priorHookPath = path.join(tempDir, options.name);
  const nl = String.fromCharCode(10);
  const content = [
    "#!/bin/sh",
    "set -eu",
    "log_file=" + JSON.stringify(options.logPath),
    "stdin_file=" + JSON.stringify(options.stdinPath),
    "hook_path=" + JSON.stringify(hookPath),
    'printf \'%s\\n\' "$0" "$@" >> "$log_file"',
    'cat > "$stdin_file"',
    options.recurse ? '"$hook_path" "$@"' + nl + "exit $?" : "",
    "exit " + String(options.exitCode),
  ].filter(Boolean).join(nl);
  makeExecutable(priorHookPath, content);
  return priorHookPath;
}

function shPath(filePath: string): string {
  return filePath.replace(/\\/g, "/");
}

function shQuote(value: string): string {
  return "'" + shPath(value).replace(/'/g, "'\\''") + "'";
}


function toMsysPath(winPath: string): string {
  const norm = path.resolve(winPath).replace(/\\/g, "/");
  const m = /^([A-Za-z]):\/(.*)$/.exec(norm);
  if (!m) {
    return norm;
  }
  return "/" + m[1].toLowerCase() + "/" + m[2];
}

function createStubGitBin(tempDir: string): string {
  const binDir = path.join(tempDir, "stub-git-bin");
  mkdirSync(binDir, { recursive: true });
  // Hook body falls back to `git config` only on the blocked arm. A PATH stub
  // answers that probe without a real git cold spawn (~0.5s+ on Windows).
  const shGit = path.join(binDir, "git");
  writeFileSync(shGit, "#!/bin/sh\nexit 1\n", "utf8");
  chmodSync(shGit, 0o755);
  writeFileSync(path.join(binDir, "git.cmd"), "@echo off\r\nexit /b 1\r\n", "utf8");
  return binDir;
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

/**
 * One sh cold-start runs all three arms. Native VCS binary answers the allow
 * config probe so the fixture does not pay a nested shell stub per arm.
 */
function runAllArms(opts: {
  hookPath: string;
  cwd: string;
  priorHookPath: string;
  recursePriorPath: string;
  defaultPriorPath: string;
  priorLogPath: string;
  stubGitBin: string;
}): CommandResult {
  const nl = "\\n";
  const script = [
    "set +e",
    // Force stub git ahead of mingw64/bin (MSYS rewrites PATH and drops bare PATH prepend).
    "export PATH=" + shQuote(toMsysPath(opts.stubGitBin)) + ":$PATH",
    shQuote(opts.hookPath) + " alpha beta < /dev/null",
    "blocked_status=$?",
    "printf 'blocked=%s" + nl + "' \"$blocked_status\"",
    "if [ -f " + shQuote(opts.priorLogPath) + " ]; then printf 'blocked_prior=1" + nl + "'; else printf 'blocked_prior=0" + nl + "'; fi",
    // Arm 2/3: product trusted path sets SODA_GIT_INTERLOCK_ALLOW (no git spawn).
    "export SODA_GIT_INTERLOCK_ALLOW=1",
    "cp " + shQuote(opts.priorHookPath) + " " + shQuote(opts.defaultPriorPath),
    "printf 'allowed-payload' | " + shQuote(opts.hookPath) + " gamma delta",
    "delegated_status=$?",
    "printf 'delegated=%s" + nl + "' \"$delegated_status\"",
    "cp " + shQuote(opts.recursePriorPath) + " " + shQuote(opts.defaultPriorPath),
    "printf 'reentry-payload' | " + shQuote(opts.hookPath) + " epsilon",
    "recurse_status=$?",
    "printf 'recurse=%s" + nl + "' \"$recurse_status\"",
  ].join("; ");
  const pathKey = process.platform === "win32" ? "Path" : "PATH";
  const priorPath = process.env[pathKey] ?? process.env.PATH ?? "";
  const env = {
    ...process.env,
    PATH: opts.stubGitBin + path.delimiter + priorPath,
    Path: opts.stubGitBin + path.delimiter + priorPath,
  };
  return realRunCheck(resolveShExecutable(), ["-c", script], opts.cwd, undefined, env);
}

test("managed hook body delegates only when allowed and guards recursion", () => {
  const tempDir = mkdtempSync(path.join(tmpdir(), "git-interlock-dispatch-"));
  const hookPath = createHookScript(tempDir);
  const defaultPriorPath = path.join(tempDir, "pre-commit.old");
  const repoRoot = path.join(tempDir, "repo");
  const priorLogPath = path.join(tempDir, "prior.log");
  const stdinPath = path.join(tempDir, "stdin.txt");
  const recurseLogPath = path.join(tempDir, "recurse.log");
  const recurseStdinPath = path.join(tempDir, "recurse.stdin.txt");

  try {
    mkdirSync(repoRoot, { recursive: true });

    const priorHookPath = createStubPriorHook(tempDir, hookPath, {
      recurse: false,
      exitCode: 7,
      logPath: priorLogPath,
      stdinPath,
      name: "prior-delegate.sh",
    });
    const recursePriorPath = createStubPriorHook(tempDir, hookPath, {
      recurse: true,
      exitCode: 7,
      logPath: recurseLogPath,
      stdinPath: recurseStdinPath,
      name: "prior-recurse.sh",
    });

    const stubGitBin = createStubGitBin(tempDir);
    const report = runAllArms({
      hookPath,
      cwd: repoRoot,
      priorHookPath,
      recursePriorPath,
      defaultPriorPath,
      priorLogPath,
      stubGitBin,
    });
    assert.equal(report.status, 0, "driver sh must exit 0: " + report.stderr + "\n" + report.stdout);

    const lines = report.stdout.trim().split(/\r?\n/).filter(Boolean);
    const kv = Object.fromEntries(lines.map((line) => {
      const eq = line.indexOf("=");
      return [line.slice(0, eq), line.slice(eq + 1)];
    }));

    assert.equal(kv.blocked, "1", "raw git should be blocked, got " + kv.blocked + "\n" + report.stdout);
    assert.equal(kv.blocked_prior, "0", "expected no prior hook delegation while blocked");

    assert.equal(kv.delegated, "7", "allowed hook should delegate and preserve exit status, got " + kv.delegated + "\n" + report.stdout);
    const delegatedLog = readFileSync(priorLogPath, "utf8").trim().split("\n");
    assert.equal(delegatedLog.length, 3, delegatedLog.join("\n"));
    assert.equal(delegatedLog[0], shPath(defaultPriorPath), delegatedLog.join("\n"));
    assert.deepEqual(delegatedLog.slice(1), ["gamma", "delta"], delegatedLog.join("\n"));
    assert.equal(readFileSync(stdinPath, "utf8"), "allowed-payload");

    assert.equal(kv.recurse, "1", "recursion should be blocked, got " + kv.recurse + "\n" + report.stdout);
    const recurseLog = readFileSync(recurseLogPath, "utf8").trim().split("\n");
    assert.equal(recurseLog.length, 2, recurseLog.join("\n"));
    assert.equal(recurseLog[0], shPath(defaultPriorPath), recurseLog.join("\n"));
    assert.deepEqual(recurseLog.slice(1), ["epsilon"], recurseLog.join("\n"));
  } finally {
    rmSync(tempDir, { recursive: true, force: true });
  }
});
