import { mkdir, open } from 'node:fs/promises';
import * as path from 'node:path';
import properLockfile from 'proper-lockfile';

export async function withBuildStateLock(root, criticalFn) {
  const resolvedRoot = path.resolve(root);
  const testResultsDir = path.join(resolvedRoot, 'test-results');
  const lockFilePath = path.join(testResultsDir, '.build-state.lock');

  await mkdir(testResultsDir, { recursive: true });
  const lockHandle = await open(lockFilePath, 'a');
  await lockHandle.close();

  const release = await properLockfile.lock(lockFilePath, {
    realpath: false,
    stale: 30000,
    retries: {
      retries: 50,
      factor: 1.2,
      minTimeout: 20,
      maxTimeout: 200,
    },
  });

  try {
    return await criticalFn();
  } finally {
    await release();
  }
}

export default withBuildStateLock;
