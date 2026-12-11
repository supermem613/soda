#!/usr/bin/env node
// Resolves which version-control surface a repo supports, then prints the exact commands
// to use for it. Soda (sd) is preferred, but only `sd status` works in a plain git repo:
// every other sd verb exits 1 with "not a soda workspace". Skills call this instead of
// hardcoding either surface, so one probe decides the mode and no skill can drift.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const USAGE = [
  'Usage:',
  '  node vcs-mode.mjs [--cwd <path>]   Print {mode, repo facts, commands} as JSON.',
  '',
  'Exit 0 in any git repo. Exit 1 when the path is not a git repo. Exit 2 on usage error.',
  'mode is "soda" when the repo is sd-initialized, otherwise "git".'
].join('\n');

function runSd(args, cwd) {
  // sd is an npm .cmd shim on Windows, which Node refuses to spawn without a shell.
  // The command is a fixed literal with no interpolated input, so there is no injection
  // surface. Passing one string rather than a string plus an args array avoids DEP0190.
  const result = spawnSync(['sd', ...args].join(' '), { cwd, encoding: 'utf8', shell: true });
  if (result.error || typeof result.stdout !== 'string') return null;
  try {
    return JSON.parse(result.stdout);
  } catch {
    return null;
  }
}

export const SODA_COMMANDS = Object.freeze({
  status: 'sd status',
  diff: 'sd diff',
  diffStat: 'sd diff -v stat',
  log: 'sd history',
  show: 'sd print <file>@<rev>',
  blame: 'sd annotate <file>',
  stage: 'sd chunk <file>:<start>-<end>',
  commit: 'sd submit -d "<description>"',
  push: 'sd push',
  branchCreate: 'sd stream create <name>',
  branchSwitch: 'sd stream switch <name>',
  revert: 'sd revert <files...>'
});

export const GIT_COMMANDS = Object.freeze({
  status: 'git status --short',
  diff: 'git --no-pager diff',
  diffStat: 'git --no-pager diff --stat',
  log: 'git --no-pager log --oneline',
  show: 'git --no-pager show <rev>:<file>',
  blame: 'git --no-pager blame <file>',
  stage: 'git add',
  commit: 'git commit -F <message-file>',
  push: 'git push',
  branchCreate: 'git checkout -b <name>',
  branchSwitch: 'git checkout <name>',
  revert: 'git checkout -- <files...>'
});

export function resolveVcsMode(cwd = process.cwd()) {
  const status = runSd(['status'], cwd);
  if (!status || status.ok !== true) {
    return {
      ok: false,
      error: status?.error ?? 'not a git repository, or sd is unavailable on PATH',
      hint: 'Run this inside a git repo. sd status works in any git repo, initialized or not.'
    };
  }

  const summary = status.data?.summary ?? {};
  const soda = summary.initialized === true;

  return {
    ok: true,
    mode: soda ? 'soda' : 'git',
    initialized: soda,
    repoRoot: summary.repoRoot ?? null,
    branch: summary.branch ?? null,
    head: summary.head ?? null,
    upstream: summary.upstream ?? null,
    remoteUrl: summary.remoteUrl ?? null,
    repository: summary.repository ?? null,
    ahead: summary.ahead ?? 0,
    behind: summary.behind ?? 0,
    clean: summary.clean === true,
    added: summary.added ?? 0,
    changed: summary.changed ?? 0,
    deleted: summary.deleted ?? 0,
    opened: summary.opened ?? 0,
    conflicts: summary.conflicts ?? 0,
    commands: soda ? { ...SODA_COMMANDS } : { ...GIT_COMMANDS }
  };
}

function main(argv) {
  const args = argv.slice(2);
  if (args[0] === '--help' || args[0] === '-h') {
    process.stdout.write(`${USAGE}\n`);
    return 0;
  }

  let cwd = process.cwd();
  const cwdIndex = args.indexOf('--cwd');
  if (cwdIndex !== -1) {
    if (!args[cwdIndex + 1]) {
      process.stdout.write(`${JSON.stringify({ ok: false, error: '--cwd requires a path' })}\n`);
      return 2;
    }
    cwd = args[cwdIndex + 1];
  }

  const resolved = resolveVcsMode(cwd);
  process.stdout.write(`${JSON.stringify(resolved, null, 2)}\n`);
  return resolved.ok ? 0 : 1;
}

// Skills reach this file through a junction, and Node resolves that junction before it
// assigns import.meta.url. Comparing the two paths as raw text would therefore never match
// and the CLI would exit 0 printing nothing. Compare real paths so either route runs.
function isEntrypoint() {
  const invoked = process.argv[1];
  if (!invoked) return false;
  try {
    return fs.realpathSync(invoked) === fs.realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return path.resolve(invoked) === fileURLToPath(import.meta.url);
  }
}

if (isEntrypoint()) {
  process.exitCode = main(process.argv);
}
