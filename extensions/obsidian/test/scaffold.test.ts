import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';

const packageRoot = path.join(process.cwd(), 'extensions', 'obsidian');
const readJson = (fileName: string) =>
  JSON.parse(fs.readFileSync(path.join(packageRoot, fileName), 'utf8'));

test('Obsidian package metadata stays aligned', () => {
  const packageJson = readJson('package.json');
  const manifest = readJson('manifest.json');
  const versions = readJson('versions.json');

  assert.equal(manifest.id, 'soda-for-obsidian');
  assert.equal(manifest.version, packageJson.version);
  assert.equal(manifest.version, '0.1.0');
  assert.equal(manifest.isDesktopOnly, true);
  assert.equal(versions[manifest.version], manifest.minAppVersion);
  assert.equal(packageJson.private, true);
  assert.equal(packageJson.scripts.build, 'node esbuild.mjs');
  assert.deepEqual(packageJson.dependencies, {});
});

test('Obsidian package build and local-install toolchain stays pinned', () => {
  const buildScript = fs.readFileSync(path.join(packageRoot, 'esbuild.mjs'), 'utf8');
  const installScript = fs.readFileSync(
    path.join(packageRoot, 'scripts', 'install-local.mjs'),
    'utf8',
  );
  const gitignore = fs.readFileSync(path.join(packageRoot, '.gitignore'), 'utf8');

  assert.match(buildScript, /entryPoints:\s*\[path\.join\(packageRoot, 'src', 'main\.ts'\)\]/);
  assert.match(buildScript, /const externals = \[[\s\S]*['"]obsidian['"][\s\S]*\]/);
  assert.match(buildScript, /external:\s*externals/);
  assert.match(gitignore, /^main\.js$/m);
  assert.match(gitignore, /^node_modules\/?$/m);
  assert.match(installScript, /process\.argv\.slice\(2\)/);
  assert.match(installScript, /['"]--vault['"]/);
  assert.doesNotMatch(installScript, /process\.env/);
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
