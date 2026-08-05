import { build } from 'esbuild';
import { builtinModules } from 'node:module';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const packageRoot = path.dirname(fileURLToPath(import.meta.url));
const externals = [
  'obsidian',
  'electron',
  ...builtinModules,
  ...builtinModules.map((moduleName) => `node:${moduleName}`),
];

await build({
  absWorkingDir: packageRoot,
  entryPoints: [path.join(packageRoot, 'src', 'main.ts')],
  outfile: path.join(packageRoot, 'main.js'),
  bundle: true,
  platform: 'node',
  format: 'cjs',
  external: externals,
  sourcemap: false,
});
