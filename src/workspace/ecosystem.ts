import { fs } from '../platform/hostFs.js';
import path from 'node:path';

export type PackageManager = 'npm' | 'yarn' | 'pnpm' | 'rush';

export interface SetupPlan {
  manager: PackageManager;
  installArgs: string[];
  hintOnly: boolean;
  reason: string;
}

export function detectSetupPlan(worktreePath: string): SetupPlan | null {
  const rushJsonPath = path.join(worktreePath, 'rush.json');
  if (fs.existsSync(rushJsonPath)) {
    return {
      manager: 'rush',
      installArgs: ['install'],
      hintOnly: true,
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
    packageJson = JSON.parse(packageJsonContents) as { packageManager?: unknown };
  } catch {
    packageJson = undefined;
  }

  if (packageJson && typeof packageJson.packageManager === 'string') {
    const packageManager = packageJson.packageManager;
    if (packageManager.startsWith('yarn@')) {
      return {
        manager: 'yarn',
        installArgs: ['install', '--immutable'],
        hintOnly: false,
        reason: 'packageManager field: yarn',
      };
    }

    if (packageManager.startsWith('pnpm@')) {
      return {
        manager: 'pnpm',
        installArgs: ['install', '--frozen-lockfile'],
        hintOnly: false,
        reason: 'packageManager field: pnpm',
      };
    }

    if (packageManager.startsWith('npm@')) {
      const hasNpmLockfile = fs.existsSync(path.join(worktreePath, 'package-lock.json')) || fs.existsSync(path.join(worktreePath, 'npm-shrinkwrap.json'));
      return {
        manager: 'npm',
        installArgs: hasNpmLockfile ? ['ci', '--no-audit', '--no-fund'] : ['install', '--no-audit', '--no-fund'],
        hintOnly: false,
        reason: 'packageManager field: npm',
      };
    }
  }

  if (fs.existsSync(path.join(worktreePath, 'pnpm-lock.yaml'))) {
    return {
      manager: 'pnpm',
      installArgs: ['install', '--frozen-lockfile'],
      hintOnly: false,
      reason: 'pnpm-lock.yaml',
    };
  }

  if (fs.existsSync(path.join(worktreePath, 'yarn.lock'))) {
    return {
      manager: 'yarn',
      installArgs: ['install', '--immutable'],
      hintOnly: false,
      reason: 'yarn.lock',
    };
  }

  if (fs.existsSync(path.join(worktreePath, 'package-lock.json')) || fs.existsSync(path.join(worktreePath, 'npm-shrinkwrap.json'))) {
    return {
      manager: 'npm',
      installArgs: ['ci', '--no-audit', '--no-fund'],
      hintOnly: false,
      reason: 'package-lock.json',
    };
  }

  return {
    manager: 'npm',
    installArgs: ['install', '--no-audit', '--no-fund'],
    hintOnly: false,
    reason: 'package.json only',
  };
}
