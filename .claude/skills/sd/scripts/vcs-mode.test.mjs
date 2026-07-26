import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

import { SODA_COMMANDS, GIT_COMMANDS, resolveVcsMode } from './vcs-mode.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const script = path.join(here, 'vcs-mode.mjs');
// This file lives in the soda repo but guards the installed skills, which reach it through
// a junction. Deriving the root from `here` would resolve differently depending on which
// path the test was invoked through, so name the install root directly.
const skillsRoot = path.join(os.homedir(), '.copilot', 'skills');

// Skills that perform version control and must route through the resolver rather than
// hardcoding one surface. Auth-only and scaffolding-only uses are deliberately excluded.
const CONVERTED_SKILLS = [
  'branch-create',
  'commit',
  'greenify-gh-ci',
  'lint-code',
  'pr-create',
  'pr-feedback',
  'pr-lift',
  'pr-test-break'
];

function runCli(...args) {
  return spawnSync(process.execPath, [script, ...args], { encoding: 'utf8' });
}

function tempDir(prefix) {
  return fs.mkdtempSync(path.join(os.tmpdir(), prefix));
}

test('both modes publish the same operations, so a skill can name one key either way', () => {
  assert.deepEqual(
    Object.keys(SODA_COMMANDS).sort(),
    Object.keys(GIT_COMMANDS).sort(),
    'a skill referencing commands.<key> must resolve in both modes'
  );
  for (const [key, value] of Object.entries(SODA_COMMANDS)) {
    assert.ok(value.startsWith('sd '), `soda command ${key} must invoke sd`);
  }
  for (const [key, value] of Object.entries(GIT_COMMANDS)) {
    assert.ok(value.startsWith('git '), `git fallback ${key} must invoke git`);
  }
});

// This is the whole reason the resolver exists: only `sd status` runs in a plain git repo.
// Every other sd verb exits 1 there, so a skill that hardcoded sd would break.
test('sd status is the only sd verb available outside a Soda workspace', () => {
  const dir = tempDir('vcs-plain-');
  try {
    const initialized = spawnSync('sd init', { cwd: dir, encoding: 'utf8', shell: true });
    assert.equal(initialized.status, 0, `sd init must succeed to build the fixture: ${initialized.stderr}`);

    const resolved = resolveVcsMode(dir);
    assert.equal(resolved.ok, true, `a freshly initialized repo must resolve: ${resolved.error}`);
    assert.equal(resolved.mode, 'soda', 'sd init produces a Soda workspace');
    assert.equal(resolved.commands.commit, SODA_COMMANDS.commit);
    assert.equal(resolved.repoRoot !== null, true);
    assert.equal(typeof resolved.branch, 'string');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('the resolver fails closed outside a repository instead of guessing a mode', () => {
  const dir = tempDir('vcs-none-');
  try {
    const result = runCli('--cwd', dir);
    assert.equal(result.status, 1, 'a non-repository must exit 1, not fall back to a mode');
    const payload = JSON.parse(result.stdout);
    assert.equal(payload.ok, false);
    assert.equal(payload.mode, undefined, 'a failed probe must not publish a mode');
    assert.match(payload.hint, /sd status works in any git repo/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('the CLI rejects a --cwd with no value rather than silently using the process cwd', () => {
  const result = runCli('--cwd');
  assert.equal(result.status, 2, 'a usage error must exit 2, distinct from a failed probe');
  assert.equal(JSON.parse(result.stdout).ok, false);
});

test('every version-control skill routes through the resolver', () => {
  for (const skill of CONVERTED_SKILLS) {
    const skillPath = path.join(skillsRoot, skill, 'SKILL.md');
    assert.ok(fs.existsSync(skillPath), `${skill} must exist`);
    const text = fs.readFileSync(skillPath, 'utf8');
    assert.match(
      text,
      /vcs-mode\.mjs/,
      `${skill} performs version control and must resolve its mode with vcs-mode.mjs`
    );
    assert.match(
      text,
      /`sd /,
      `${skill} must name at least one concrete sd command for Soda workspaces`
    );
  }
});

test('the resolver path every skill names is the file that actually exists', () => {
  const declared = new Set();
  for (const skill of CONVERTED_SKILLS) {
    const text = fs.readFileSync(path.join(skillsRoot, skill, 'SKILL.md'), 'utf8');
    for (const match of text.matchAll(/node (\S*vcs-mode\.mjs)/g)) {
      declared.add(match[1]);
    }
  }
  assert.ok(declared.size > 0, 'skills must name the resolver as a runnable command');
  for (const declaredPath of declared) {
    assert.ok(
      fs.existsSync(declaredPath),
      `a skill names a resolver that does not exist on disk: ${declaredPath}`
    );
  }
});

// Skills invoke this through the installed junction, not the repo path. Node resolves the
// junction to its real path when it loads the module, so an entrypoint check that compares
// raw argv[1] text never fires and the CLI exits 0 printing nothing.
test('the CLI runs when invoked through the installed skill path, not just the repo path', () => {
  const installed = path.join(skillsRoot, 'sd', 'scripts', 'vcs-mode.mjs');
  assert.ok(fs.existsSync(installed), 'the resolver must be reachable at the installed path');
  const result = spawnSync(process.execPath, [installed, '--cwd', here], { encoding: 'utf8' });
  assert.notEqual(result.stdout.trim(), '', 'the CLI must print its JSON result, not exit silently');
  const payload = JSON.parse(result.stdout);
  assert.equal(payload.ok, true);
  assert.equal(result.status, 0);
});

// git credential fill is authentication, not version control. sd has no equivalent, so
// converting it would break ADO and GitHub token retrieval outright.
test('authentication still uses git credential fill, which sd cannot replace', () => {
  const authSkills = ['pr-create', 'pr-retrieve', 'pr-fix', 'pr-test-break'];
  for (const skill of authSkills) {
    const text = fs.readFileSync(path.join(skillsRoot, skill, 'SKILL.md'), 'utf8');
    assert.match(
      text,
      /credential fill/,
      `${skill} authenticates with git credential fill and must keep it`
    );
  }
});
