import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const packageRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  '..',
);
const readJson = (fileName: string) =>
  JSON.parse(fs.readFileSync(path.join(packageRoot, fileName), 'utf8'));

test('Obsidian package metadata stays aligned', () => {
  const packageJson = readJson('package.json');
  const manifest = readJson('manifest.json');
  const versions = readJson('versions.json');
  const ciWorkflow = fs.readFileSync(
    path.resolve(packageRoot, '..', '..', '.github', 'workflows', 'ci.yml'),
    'utf8',
  );

  assert.equal(manifest.id, 'soda-for-obsidian');
  assert.equal(manifest.version, packageJson.version);
  assert.equal(manifest.version, '0.2.1');
  assert.equal(manifest.isDesktopOnly, true);
  assert.equal(versions[manifest.version], manifest.minAppVersion);
  assert.equal(packageJson.private, true);
  assert.equal(packageJson.engines?.node, '>=26.0.0');
  assert.equal(packageJson.scripts.build, 'node esbuild.mjs');
  assert.equal(packageJson.scripts.test, 'node --test test/*.test.ts');
  assert.deepEqual(packageJson.dependencies, {});
  assert.match(ciWorkflow, /^\s*node-version:\s*26\s*$/m);
});

test('Obsidian package build and local-install toolchain stays pinned', () => {
  const buildScript = fs.readFileSync(path.join(packageRoot, 'esbuild.mjs'), 'utf8');
  const installScript = fs.readFileSync(
    path.join(packageRoot, 'scripts', 'install-local.mjs'),
    'utf8',
  );
  const powerShellInstaller = fs.readFileSync(
    path.join(packageRoot, 'install-plugin.ps1'),
    'utf8',
  );
  const readme = fs.readFileSync(path.join(packageRoot, 'README.md'), 'utf8');
  const gitignore = fs.readFileSync(path.join(packageRoot, '.gitignore'), 'utf8');

  assert.match(buildScript, /entryPoints:\s*\[path\.join\(packageRoot, 'src', 'main\.ts'\)\]/);
  assert.match(buildScript, /const externals = \[[\s\S]*['"]obsidian['"][\s\S]*\]/);
  assert.match(buildScript, /external:\s*externals/);
  assert.match(gitignore, /^main\.js$/m);
  assert.match(gitignore, /^node_modules\/?$/m);
  assert.match(installScript, /process\.argv\.slice\(2\)/);
  assert.match(installScript, /['"]--vault['"]/);
  assert.doesNotMatch(installScript, /process\.env/);
  assert.match(powerShellInstaller, /\[Parameter\(Mandatory\)\]/);
  assert.match(powerShellInstaller, /\[string\]\$VaultPath/);
  assert.match(powerShellInstaller, /npm install --no-package-lock/);
  assert.match(powerShellInstaller, /npm run build/);
  assert.match(powerShellInstaller, /scripts[\\/]install-local\.mjs/);
  assert.match(powerShellInstaller, /--vault \$VaultPath/);
  assert.match(readme, /install-plugin\.ps1/);
});

test('Obsidian package TypeScript configuration stays strict', () => {
  const tsconfig = readJson('tsconfig.json');

  assert.equal(tsconfig.compilerOptions.strict, true);
  assert.equal(tsconfig.compilerOptions.noUncheckedIndexedAccess, true);
});

test('Obsidian entry point has a minimal plugin lifecycle', () => {
  const main = fs.readFileSync(path.join(packageRoot, 'src', 'main.ts'), 'utf8');
  const imports = [...main.matchAll(/from\s+['"]([^'"]+)['"]/g)].flatMap(
    ([, specifier]) => (specifier === undefined ? [] : [specifier]),
  );

  assert.match(main, /export\s+default\s+class\s+\w+\s+extends\s+Plugin/);
  assert.match(main, /\bonload\s*\(/);
  assert.match(main, /\bonunload\s*\(/);
  assert.ok(
    imports.every(
      (specifier) =>
        specifier === 'obsidian' ||
        specifier.startsWith('./') ||
        specifier.startsWith('../'),
    ),
  );
});
