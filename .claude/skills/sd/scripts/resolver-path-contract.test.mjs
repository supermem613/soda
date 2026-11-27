import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { spawnSync } from 'node:child_process';

const skillsRoot = path.resolve(import.meta.dirname, '..', '..');
const commands = [];

for (const skill of fs.readdirSync(skillsRoot, { withFileTypes: true })) {
  if (!skill.isDirectory()) continue;
  const skillDir = path.join(skillsRoot, skill.name);
  const skillFile = path.join(skillDir, 'SKILL.md');
  if (!fs.existsSync(skillFile)) continue;
  const text = fs.readFileSync(skillFile, 'utf8');
  for (const match of text.matchAll(/\bnode\s+(?:"([^"]*vcs-mode\.mjs)"|(\S*vcs-mode\.mjs))/g)) {
    const raw = match[1] ?? match[2];
    const resolver = raw.replace(/<skill-base>/g, skillDir);
    commands.push({ skill: skill.name, resolver });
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
