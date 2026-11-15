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
const skillsRoot = path.resolve(here, '..', '..');

const installedSkills = fs.readdirSync(skillsRoot, { withFileTypes: true })
  .filter(entry => entry.isDirectory())
  .map(entry => path.join(skillsRoot, entry.name, 'SKILL.md'))
  .filter(skillPath => fs.existsSync(skillPath));
const vcsSkillPaths = installedSkills.filter(
  skillPath => fs.readFileSync(skillPath, 'utf8').includes('vcs-mode.mjs')
);
const authSkillPaths = ['pr-create', 'pr-retrieve', 'pr-fix', 'pr-test-break']
  .map(skill => path.join(skillsRoot, skill, 'SKILL.md'))
  .filter(skillPath => fs.existsSync(skillPath));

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
  assert.ok(vcsSkillPaths.length > 0, 'this installation must publish resolver commands');
  for (const skillPath of vcsSkillPaths) {
    const skill = path.basename(path.dirname(skillPath));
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

test('the resolver command every skill names runs successfully', () => {
  const declared = new Set();
  for (const skillPath of vcsSkillPaths) {
    const text = fs.readFileSync(skillPath, 'utf8');
    for (const match of text.matchAll(/node (?:"([^"]*vcs-mode\.mjs)"|(\S*vcs-mode\.mjs))/g)) {
      const commandPath = (match[1] ?? match[2]).replace('<skill-base>', path.dirname(skillPath));
      declared.add(path.resolve(path.dirname(skillPath), commandPath));
    }
  }
  assert.ok(declared.size > 0, 'skills must name the resolver as a runnable command');
  for (const declaredPath of declared) {
    assert.equal(fs.realpathSync(declaredPath), fs.realpathSync(script),
      'each installed skill must call the resolver in its own tree');
    const result = spawnSync(process.execPath, [declaredPath, '--help'], { encoding: 'utf8' });
    assert.deepEqual(
      { status: result.status, stdout: result.stdout },
      { status: 0, stdout: runCli('--help').stdout },
      `a skill must name a runnable resolver: ${declaredPath}\n${result.stderr}`
    );
  }
});

// Skills invoke this through the installed junction, not the repo path. Node resolves the
// junction to its real path when it loads the module, so an entrypoint check that compares
// raw argv[1] text never fires and the CLI exits 0 printing nothing.
test('the CLI runs when invoked through the installed skill path, not just the repo path', () => {
  const installed = path.join(skillsRoot, 'sd', 'scripts', 'vcs-mode.mjs');
  const dir = tempDir('vcs-installed-');
  try {
    const initialized = spawnSync('sd init', { cwd: dir, encoding: 'utf8', shell: true });
    assert.equal(initialized.status, 0, `sd init must succeed to build the fixture: ${initialized.stderr}`);
    const result = spawnSync(process.execPath, [installed, '--cwd', dir], { encoding: 'utf8' });
    assert.equal(result.status, 0, result.stderr);
    const payload = JSON.parse(result.stdout);
    assert.equal(payload.ok, true);
    assert.equal(payload.mode, 'soda');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// git credential fill is authentication, not version control. sd has no equivalent, so
// converting it would break ADO and GitHub token retrieval outright.
test('authentication still uses git credential fill, which sd cannot replace', {
  skip: authSkillPaths.length === 0 ? 'This tree has no PR authentication skills.' : false
}, () => {
  for (const skillPath of authSkillPaths) {
    const skill = path.basename(path.dirname(skillPath));
    const text = fs.readFileSync(skillPath, 'utf8');
    assert.match(
      text,
      /credential fill/,
      `${skill} authenticates with git credential fill and must keep it`
    );
  }
});
