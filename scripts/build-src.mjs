import { spawn } from 'node:child_process';
import * as path from 'node:path';
import { pathToFileURL } from 'node:url';
import withBuildStateLock from './build-state-lock.mjs';

export async function buildSrc(root = process.cwd()) {
  const resolvedRoot = path.resolve(root);
  return withBuildStateLock(resolvedRoot, async () => {
    const compilerPath = path.join(resolvedRoot, 'node_modules', 'typescript', 'lib', 'tsc.js');

    await new Promise((resolve, reject) => {
      const child = spawn(process.execPath, [compilerPath], {
        cwd: resolvedRoot,
        stdio: 'inherit',
      });

      child.once('error', reject);
      child.once('exit', (code, signal) => {
        if (signal) {
          reject(new Error(`TypeScript compiler terminated with signal ${signal}`));
          return;
        }

        if (code !== 0) {
          reject(new Error(`TypeScript compiler exited with code ${code}`));
          return;
        }

        resolve();
      });
    });
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  buildSrc(process.cwd()).catch((error) => {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 1;
  });
}
