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
  it('returns null for an empty directory', () => {
    withTempDir((tmpDir) => {
      assert.equal(detectSetupPlan(tmpDir), null);
    });
  });

  it('defaults to npm when package.json exists without lockfiles', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo' }));
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'npm',
        installArgs: ['install', '--no-audit', '--no-fund'],
        hintOnly: false,
        viaCorepack: false,
        reason: 'package.json only',
      });
    });
  });

  it('prefers npm ci when package-lock.json exists', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo' }));
      fs.writeFileSync(path.join(tmpDir, 'package-lock.json'), '{}');
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'npm',
        installArgs: ['ci', '--no-audit', '--no-fund'],
        hintOnly: false,
        viaCorepack: false,
        reason: 'package-lock.json',
      });
    });
  });

  it('prefers npm ci when npm-shrinkwrap.json exists', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo' }));
      fs.writeFileSync(path.join(tmpDir, 'npm-shrinkwrap.json'), '{}');
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'npm',
        installArgs: ['ci', '--no-audit', '--no-fund'],
        hintOnly: false,
        viaCorepack: false,
        reason: 'package-lock.json',
      });
    });
  });

  it('prefers pnpm when pnpm-lock.yaml exists', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo' }));
      fs.writeFileSync(path.join(tmpDir, 'pnpm-lock.yaml'), 'lockfileVersion: 9.0');
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'pnpm',
        installArgs: ['install', '--frozen-lockfile'],
        hintOnly: false,
        viaCorepack: false,
        reason: 'pnpm-lock.yaml',
      });
    });
  });

  it('prefers yarn when yarn.lock exists', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo' }));
      fs.writeFileSync(path.join(tmpDir, 'yarn.lock'), '');
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'yarn',
        installArgs: ['install', '--immutable'],
        hintOnly: false,
        viaCorepack: false,
        reason: 'yarn.lock',
      });
    });
  });

  it('detects rush monorepos before reading package.json', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'rush.json'), '{}');
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'rush',
        installArgs: ['install'],
        hintOnly: true,
        viaCorepack: false,
        reason: "Rush monorepo detected; run 'rush install' or 'rush update' manually (too heavy to auto-run).",
      });
    });
  });

  it('uses packageManager field for yarn via corepack when no yarn.lock exists', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ packageManager: 'yarn@4.1.0' }));
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'yarn',
        installArgs: ['install', '--immutable'],
        hintOnly: false,
        viaCorepack: true,
        reason: 'packageManager field: yarn',
      });
    });
  });

  it('uses packageManager field for pnpm via corepack', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ packageManager: 'pnpm@9.0.0' }));
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'pnpm',
        installArgs: ['install', '--frozen-lockfile'],
        hintOnly: false,
        viaCorepack: true,
        reason: 'packageManager field: pnpm',
      });
    });
  });

  it('falls back to yarn lockfile when package.json is malformed', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), '{not valid json');
      fs.writeFileSync(path.join(tmpDir, 'yarn.lock'), '');
      assert.deepStrictEqual(detectSetupPlan(tmpDir), {
        manager: 'yarn',
        installArgs: ['install', '--immutable'],
        hintOnly: false,
        viaCorepack: false,
        reason: 'yarn.lock',
      });
    });
  });
});

describe('detectCheckPlan', () => {
  it('returns a check plan for a real test script', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo', scripts: { test: 'node --test' } }));
      assert.deepStrictEqual(detectCheckPlan(tmpDir), {
        manager: 'npm',
        runArgs: ['run', 'test'],
        reason: 'scripts.test',
      });
    });
  });

  it('returns null for the npm stub test script', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo', scripts: { test: 'echo "Error: no test specified" && exit 1' } }));
      assert.equal(detectCheckPlan(tmpDir), null);
    });
  });

  it('returns null when package.json is missing', () => {
    withTempDir((tmpDir) => {
      assert.equal(detectCheckPlan(tmpDir), null);
    });
  });

  it('returns null for rush repos before reading test scripts', () => {
    withTempDir((tmpDir) => {
      fs.writeFileSync(path.join(tmpDir, 'rush.json'), '{}');
      fs.writeFileSync(path.join(tmpDir, 'package.json'), JSON.stringify({ name: 'demo', scripts: { test: 'node --test' } }));
      assert.equal(detectCheckPlan(tmpDir), null);
    });
  });
});
