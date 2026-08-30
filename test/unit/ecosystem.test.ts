import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { detectCheckPlan, detectSetupPlan } from '../../src/workspace/ecosystem.js';

function withTempDir(fn: (tmpDir: string) => void) {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'eco-'));
  try {
    fn(tmpDir);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

describe('detectSetupPlan', () => {
  it('selects a setup plan from the fixture files', () => {
    // One lock: detectSetupPlan(tmpDir) returns the manager plan. Rows are fixtures.
    const rows: Array<{
      name: string;
      files: Array<[string, string]>;
      expected: ReturnType<typeof detectSetupPlan>;
    }> = [
      { name: 'empty directory', files: [], expected: null },
      {
        name: 'package.json only',
        files: [['package.json', JSON.stringify({ name: 'demo' })]],
        expected: {
          manager: 'npm',
          installArgs: ['install', '--no-audit', '--no-fund'],
          hintOnly: false,
          viaCorepack: false,
          reason: 'package.json only',
        },
      },
      {
        name: 'package-lock.json',
        files: [
          ['package.json', JSON.stringify({ name: 'demo' })],
          ['package-lock.json', '{}'],
        ],
        expected: {
          manager: 'npm',
          installArgs: ['ci', '--no-audit', '--no-fund'],
          hintOnly: false,
          viaCorepack: false,
          reason: 'package-lock.json',
        },
      },
      {
        name: 'npm-shrinkwrap.json',
        files: [
          ['package.json', JSON.stringify({ name: 'demo' })],
          ['npm-shrinkwrap.json', '{}'],
        ],
        expected: {
          manager: 'npm',
          installArgs: ['ci', '--no-audit', '--no-fund'],
          hintOnly: false,
          viaCorepack: false,
          reason: 'package-lock.json',
        },
      },
      {
        name: 'pnpm-lock.yaml',
        files: [
          ['package.json', JSON.stringify({ name: 'demo' })],
          ['pnpm-lock.yaml', 'lockfileVersion: 9.0'],
        ],
        expected: {
          manager: 'pnpm',
          installArgs: ['install', '--frozen-lockfile'],
          hintOnly: false,
          viaCorepack: false,
          reason: 'pnpm-lock.yaml',
        },
      },
      {
        name: 'yarn.lock',
        files: [
          ['package.json', JSON.stringify({ name: 'demo' })],
          ['yarn.lock', ''],
        ],
        expected: {
          manager: 'yarn',
          installArgs: ['install', '--immutable'],
          hintOnly: false,
          viaCorepack: false,
          reason: 'yarn.lock',
        },
      },
      {
        name: 'rush.json',
        files: [['rush.json', '{}']],
        expected: {
          manager: 'rush',
          installArgs: ['install'],
          hintOnly: true,
          viaCorepack: false,
          reason: "Rush monorepo detected; run 'rush install' or 'rush update' manually (too heavy to auto-run).",
        },
      },
      {
        name: 'packageManager yarn',
        files: [['package.json', JSON.stringify({ packageManager: 'yarn@4.1.0' })]],
        expected: {
          manager: 'yarn',
          installArgs: ['install', '--immutable'],
          hintOnly: false,
          viaCorepack: true,
          reason: 'packageManager field: yarn',
        },
      },
      {
        name: 'packageManager pnpm',
        files: [['package.json', JSON.stringify({ packageManager: 'pnpm@9.0.0' })]],
        expected: {
          manager: 'pnpm',
          installArgs: ['install', '--frozen-lockfile'],
          hintOnly: false,
          viaCorepack: true,
          reason: 'packageManager field: pnpm',
        },
      },
      {
        name: 'malformed package.json with yarn.lock',
        files: [
          ['package.json', '{not valid json'],
          ['yarn.lock', ''],
        ],
        expected: {
          manager: 'yarn',
          installArgs: ['install', '--immutable'],
          hintOnly: false,
          viaCorepack: false,
          reason: 'yarn.lock',
        },
      },
    ];
    for (const row of rows) {
      withTempDir((tmpDir) => {
        for (const [name, contents] of row.files) {
          fs.writeFileSync(path.join(tmpDir, name), contents);
        }
        assert.deepStrictEqual(detectSetupPlan(tmpDir), row.expected, row.name);
      });
    }
  });
});

describe('detectCheckPlan', () => {
  it('selects a check plan from the fixture files', () => {
    // One lock: detectCheckPlan(tmpDir) returns the check plan or null. Rows are fixtures.
    const rows: Array<{
      name: string;
      files: Array<[string, string]>;
      expected: ReturnType<typeof detectCheckPlan>;
    }> = [
      {
        name: 'real test script',
        files: [['package.json', JSON.stringify({ name: 'demo', scripts: { test: 'node --test' } })]],
        expected: {
          manager: 'npm',
          runArgs: ['run', 'test'],
          reason: 'scripts.test',
        },
      },
      {
        name: 'npm stub test script',
        files: [['package.json', JSON.stringify({ name: 'demo', scripts: { test: 'echo "Error: no test specified" && exit 1' } })]],
        expected: null,
      },
      { name: 'missing package.json', files: [], expected: null },
      {
        name: 'rush before test scripts',
        files: [
          ['rush.json', '{}'],
          ['package.json', JSON.stringify({ name: 'demo', scripts: { test: 'node --test' } })],
        ],
        expected: null,
      },
    ];
    for (const row of rows) {
      withTempDir((tmpDir) => {
        for (const [name, contents] of row.files) {
          fs.writeFileSync(path.join(tmpDir, name), contents);
        }
        assert.deepStrictEqual(detectCheckPlan(tmpDir), row.expected, row.name);
      });
    }
  });
});
