import assert from 'node:assert/strict';
import * as os from 'node:os';
import * as path from 'node:path';
import { test } from 'node:test';

import { changeArchivePath } from '../support/archivePath.js';
import { TestRepo } from './harness.js';

async function runPackedApplyFlow(repo: TestRepo, archivePath: string): Promise<void> {
  await repo.open('edit', ['a.txt'], { content: 'packed\n' });

  const packOut = await repo.runSd(['pack', 'default', '-o', archivePath]);
  assert.equal(packOut.status, 0, packOut.stderr);

  const revertOut = await repo.runSd(['revert', '-a']);
  assert.equal(revertOut.status, 0, revertOut.stderr);
  assert.equal(repo.readFile('a.txt'), 'base\n');

  const applyOut = await repo.runSd(['apply', archivePath]);
  assert.equal(applyOut.status, 0, applyOut.stderr);
  assert.equal(repo.readFile('a.txt'), 'packed\n');
}

test('apply concurrency > two overlapping packed-edit applies each resolve an isolated archive path and both succeed', async () => {
  const repoA = new TestRepo({ seed: [['a.txt', 'base\n', 'init']] });
  const repoB = new TestRepo({ seed: [['a.txt', 'base\n', 'init']] });

  try {
    const archivePathA = changeArchivePath(repoA);
    const archivePathB = changeArchivePath(repoB);

    assert.notEqual(
      archivePathA,
      archivePathB,
      `the two TestRepo archive paths are equal (both resolve to ${path.join(os.tmpdir(), 'change.dpk')}) and/or a concurrent apply exited with status 1 from the clobbered shared archive`,
    );

    await Promise.all([
      runPackedApplyFlow(repoA, archivePathA),
      runPackedApplyFlow(repoB, archivePathB),
    ]);
  } finally {
    repoA.destroy();
    repoB.destroy();
  }
});
