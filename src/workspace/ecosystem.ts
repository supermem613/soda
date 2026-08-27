import { fs } from '../platform/hostFs.js';
import path from 'node:path';
import { isRuntimeString } from "../domain/runtime-type.js";

export type PackageManager = 'npm' | 'yarn' | 'pnpm' | 'rush';

export interface SetupPlan {
  manager: PackageManager;
  installArgs: string[];
  hintOnly: boolean;
  // When true, run the install through Corepack (`corepack <manager> ...`) so a
  // repo's pinned packageManager version is honored instead of a stray global.
  viaCorepack: boolean;
  reason: string;
}

export interface CheckPlan {
  manager: PackageManager;
  runArgs: string[];
  reason: string;
}

export function detectSetupPlan(worktreePath: string): SetupPlan | null {
  const rushJsonPath = path.join(worktreePath, 'rush.json');
  if (fs.existsSync(rushJsonPath)) {
    return {
      manager: 'rush',
      installArgs: ['install'],
      hintOnly: true,
      viaCorepack: false,
      reason: "Rush monorepo detected; run 'rush install' or 'rush update' manually (too heavy to auto-run).",
    };
  }

  const packageJsonPath = path.join(worktreePath, 'package.json');
  if (!fs.existsSync(packageJsonPath)) {
    return null;
  }

  let packageJson: { packageManager?: unknown } | undefined;
  try {
    const packageJsonContents = fs.readFileSync(packageJsonPath, 'utf8');
    packageJson = /* SAFETY: asserted as { packageManager?: unknown }. */ JSON.parse(packageJsonContents) as { packageManager?: unknown };
  } catch {
    packageJson = undefined;
  }

  if (packageJson && isRuntimeString(packageJson.packageManager)) {
    const packageManager = packageJson.packageManager;
    if (packageManager.startsWith('yarn@')) {
      return {
        manager: 'yarn',
        installArgs: ['install', '--immutable'],
        hintOnly: false,
        viaCorepack: true,
        reason: 'packageManager field: yarn',
      };
    }

    if (packageManager.startsWith('pnpm@')) {
      return {
        manager: 'pnpm',
        installArgs: ['install', '--frozen-lockfile'],
        hintOnly: false,
        viaCorepack: true,
        reason: 'packageManager field: pnpm',
      };
    }

    if (packageManager.startsWith('npm@')) {
      const hasNpmLockfile = fs.existsSync(path.join(worktreePath, 'package-lock.json')) || fs.existsSync(path.join(worktreePath, 'npm-shrinkwrap.json'));
      return {
        manager: 'npm',
        installArgs: hasNpmLockfile ? ['ci', '--no-audit', '--no-fund'] : ['install', '--no-audit', '--no-fund'],
        hintOnly: false,
        viaCorepack: true,
        reason: 'packageManager field: npm',
      };
    }
  }

  if (fs.existsSync(path.join(worktreePath, 'pnpm-lock.yaml'))) {
    return {
      manager: 'pnpm',
      installArgs: ['install', '--frozen-lockfile'],
      hintOnly: false,
      viaCorepack: false,
      reason: 'pnpm-lock.yaml',
    };
  }

  if (fs.existsSync(path.join(worktreePath, 'yarn.lock'))) {
    return {
      manager: 'yarn',
      installArgs: ['install', '--immutable'],
      hintOnly: false,
      viaCorepack: false,
      reason: 'yarn.lock',
    };
  }

  if (fs.existsSync(path.join(worktreePath, 'package-lock.json')) || fs.existsSync(path.join(worktreePath, 'npm-shrinkwrap.json'))) {
    return {
      manager: 'npm',
      installArgs: ['ci', '--no-audit', '--no-fund'],
      hintOnly: false,
      viaCorepack: false,
      reason: 'package-lock.json',
    };
  }

  return {
    manager: 'npm',
    installArgs: ['install', '--no-audit', '--no-fund'],
    hintOnly: false,
    viaCorepack: false,
    reason: 'package.json only',
  };
}

const NPM_NO_TEST_STUB = 'echo "Error: no test specified" && exit 1';

export function detectCheckPlan(worktreePath: string): CheckPlan | null {
  if (fs.existsSync(path.join(worktreePath, 'rush.json'))) {
    return null;
  }

  const packageJsonPath = path.join(worktreePath, 'package.json');
  if (!fs.existsSync(packageJsonPath)) {
    return null;
  }

  let packageJson: { scripts?: { test?: unknown } } | undefined;
  try {
    const packageJsonContents = fs.readFileSync(packageJsonPath, 'utf8');
    packageJson = /* SAFETY: asserted as { scripts?: { test?: unknown } }. */ JSON.parse(packageJsonContents) as { scripts?: { test?: unknown } };
  } catch {
    return null;
  }

  const testScript = packageJson?.scripts?.test;
  if (!isRuntimeString(testScript) || testScript.trim().length === 0) {
    return null;
  }

  if (testScript.trim() === NPM_NO_TEST_STUB) {
    return null;
  }

  const setup = detectSetupPlan(worktreePath);
  if (!setup) {
    return null;
  }

  return {
    manager: setup.manager,
    runArgs: ['run', 'test'],
    reason: 'scripts.test',
  };
}
