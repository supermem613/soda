import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import path from 'node:path';
import { tmpdir } from 'node:os';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';

test('compiled-output lock > serializes two overlapping withCompiledOutputLock critical sections so both updates land (no lost update)', async () => {
  const root = await mkdtemp(path.join(tmpdir(), 'compiled-output-lock-'));
  const helperPath = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../scripts/compiled-output-lock.mjs');
  const helperUrl = pathToFileURL(helperPath);
  const { withCompiledOutputLock } = await import(helperUrl.href);
  const shared = { n: 0 };

  try {
    const criticalAction = async () => {
      const read = shared.n;
      await Promise.resolve();
      shared.n = read + 1;
      return shared.n;
    };

    const results = await Promise.allSettled([
      withCompiledOutputLock(root, criticalAction),
      withCompiledOutputLock(root, criticalAction),
    ]);

    for (const result of results) {
      if (result.status !== 'fulfilled') {
        throw new assert.AssertionError({
          message: 'expected both withCompiledOutputLock calls to resolve successfully',
        });
      }
    }

    if (shared.n !== 2) {
      throw new assert.AssertionError({
        message: 'both serialized critical sections must apply their update (expected 2): 1 !== 2',
      });
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});
