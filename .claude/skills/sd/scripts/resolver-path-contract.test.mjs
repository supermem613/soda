import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

const skillsRoot = path.resolve(import.meta.dirname, '..', '..');
const commands = [];

for (const skill of fs.readdirSync(skillsRoot, { withFileTypes: true })) {
  if (!skill.isDirectory()) continue;
  const skillFile = path.join(skillsRoot, skill.name, 'SKILL.md');
  if (!fs.existsSync(skillFile)) continue;
  const text = fs.readFileSync(skillFile, 'utf8');
  for (const match of text.matchAll(/\bnode\s+(\S*vcs-mode\.mjs)\b/g)) {
    commands.push({ skill: skill.name, resolver: match[1] });
  }
}

if (commands.length === 0) {
  throw new Error('Installed skills must declare a runnable VCS resolver command');
}

for (const { skill, resolver } of commands) {
  test(`${skill} loads the resolver declared in its instructions`, () => {
    const result = spawnSync(process.execPath, [resolver, '--help'], { encoding: 'utf8' });
    assert.equal(result.status, 0, `${resolver}\n${result.stderr}`);
    assert.match(result.stdout, /^Usage:/);
  });
}
