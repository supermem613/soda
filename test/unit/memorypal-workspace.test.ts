import assert from 'node:assert/strict';
import { test } from 'node:test';

import { MemGitBackend } from '../../src/platform/memgit/backend.js';

test('flat workspace create/write/read/list behavior', () => {
  const backend = new MemGitBackend();

  const workspaceId = backend.createWorkspace({ name: 'demo' });
  assert.equal(typeof workspaceId, 'string');

  const written = backend.writeFile(workspaceId, 'notes.txt', 'hello world');
  assert.equal(written, undefined);

  assert.equal(backend.readFile(workspaceId, 'notes.txt'), 'hello world');
  assert.equal(backend.exists(workspaceId, 'notes.txt'), true);
  assert.deepEqual(backend.listFiles(workspaceId, '.'), ['notes.txt']);
});

test('clone workspace isolates writes', () => {
  const backend = new MemGitBackend();
  const workspaceId = backend.createWorkspace({ name: 'clone-demo' });
  const cloneId = backend.cloneWorkspace(workspaceId);

  assert.equal(typeof cloneId, 'string');

  backend.writeFile(workspaceId, 'a.txt', 'original');
  backend.writeFile(cloneId, 'b.txt', 'clone-only');

  assert.equal(backend.readFile(workspaceId, 'a.txt'), 'original');
  assert.equal(backend.readFile(cloneId, 'b.txt'), 'clone-only');
  assert.equal(backend.exists(workspaceId, 'b.txt'), false);
  assert.equal(backend.exists(cloneId, 'a.txt'), false);

  backend.writeFile(cloneId, 'a.txt', 'clone-updated');
  assert.equal(backend.readFile(workspaceId, 'a.txt'), 'original');
  assert.equal(backend.readFile(cloneId, 'a.txt'), 'clone-updated');

  backend.deleteWorkspace(cloneId);
  assert.equal(backend.exists(cloneId, 'a.txt'), false);
});

test('namespace-specific file operations are isolated by namespace', () => {
  const backend = new MemGitBackend();
  const workspaceId = backend.createWorkspace({ name: 'namespaced-demo' });

  backend.writeWorktreeFile(workspaceId, 'worktree.txt', 'worktree');
  backend.writeSidecarFile(workspaceId, 'sidecar.txt', 'sidecar');
  backend.writeHomeFile(workspaceId, 'home.txt', 'home');
  backend.writeTempFile(workspaceId, 'temp.txt', 'temp');

  assert.equal(backend.readWorktreeFile(workspaceId, 'worktree.txt'), 'worktree');
  assert.equal(backend.readSidecarFile(workspaceId, 'sidecar.txt'), 'sidecar');
  assert.equal(backend.readHomeFile(workspaceId, 'home.txt'), 'home');
  assert.equal(backend.readTempFile(workspaceId, 'temp.txt'), 'temp');

  assert.equal(backend.existsWorktreeFile(workspaceId, 'worktree.txt'), true);
  assert.equal(backend.existsSidecarFile(workspaceId, 'sidecar.txt'), true);
  assert.equal(backend.existsHomeFile(workspaceId, 'home.txt'), true);
  assert.equal(backend.existsTempFile(workspaceId, 'temp.txt'), true);

  assert.deepEqual(backend.listWorktreeFiles(workspaceId, '.'), ['worktree.txt']);
  assert.deepEqual(backend.listSidecarFiles(workspaceId, '.'), ['sidecar.txt']);
  assert.deepEqual(backend.listHomeFiles(workspaceId, '.'), ['home.txt']);
  assert.deepEqual(backend.listTempFiles(workspaceId, '.'), ['temp.txt']);
});

test('clone workspace copies namespace buffers without aliasing', () => {
  const backend = new MemGitBackend();
  const workspaceId = backend.createWorkspace({ name: 'buffer-clone-demo' });

  const worktreeBuffer = Buffer.from('worktree');
  backend.writeWorktreeFile(workspaceId, 'data.bin', worktreeBuffer);
  worktreeBuffer[0] = 0x78;

  const cloneId = backend.cloneWorkspace(workspaceId);

  assert.equal(backend.readWorktreeFile(workspaceId, 'data.bin'), 'worktree');
  assert.equal(backend.readWorktreeFile(cloneId, 'data.bin'), 'worktree');

  const cloneBuffer = Buffer.from('clone');
  backend.writeWorktreeFile(cloneId, 'data.bin', cloneBuffer);
  cloneBuffer[0] = 0x79;

  assert.equal(backend.readWorktreeFile(workspaceId, 'data.bin'), 'worktree');
  assert.equal(backend.readWorktreeFile(cloneId, 'data.bin'), 'clone');
});

test('clone workspace copies all namespaces and isolates writes', () => {
  const backend = new MemGitBackend();
  const workspaceId = backend.createWorkspace({ name: 'namespace-clone-demo' });

  backend.writeWorktreeFile(workspaceId, 'worktree.txt', 'original-worktree');
  backend.writeSidecarFile(workspaceId, 'sidecar.txt', 'original-sidecar');
  backend.writeHomeFile(workspaceId, 'home.txt', 'original-home');
  backend.writeTempFile(workspaceId, 'temp.txt', 'original-temp');

  const cloneId = backend.cloneWorkspace(workspaceId);

  assert.equal(backend.readWorktreeFile(cloneId, 'worktree.txt'), 'original-worktree');
  assert.equal(backend.readSidecarFile(cloneId, 'sidecar.txt'), 'original-sidecar');
  assert.equal(backend.readHomeFile(cloneId, 'home.txt'), 'original-home');
  assert.equal(backend.readTempFile(cloneId, 'temp.txt'), 'original-temp');

  backend.writeWorktreeFile(workspaceId, 'worktree.txt', 'updated-worktree');
  backend.writeSidecarFile(workspaceId, 'sidecar.txt', 'updated-sidecar');
  backend.writeHomeFile(workspaceId, 'home.txt', 'updated-home');
  backend.writeTempFile(workspaceId, 'temp.txt', 'updated-temp');

  assert.equal(backend.readWorktreeFile(cloneId, 'worktree.txt'), 'original-worktree');
  assert.equal(backend.readSidecarFile(cloneId, 'sidecar.txt'), 'original-sidecar');
  assert.equal(backend.readHomeFile(cloneId, 'home.txt'), 'original-home');
  assert.equal(backend.readTempFile(cloneId, 'temp.txt'), 'original-temp');

  backend.writeWorktreeFile(cloneId, 'worktree.txt', 'clone-worktree');
  backend.writeSidecarFile(cloneId, 'sidecar.txt', 'clone-sidecar');
  backend.writeHomeFile(cloneId, 'home.txt', 'clone-home');
  backend.writeTempFile(cloneId, 'temp.txt', 'clone-temp');

  assert.equal(backend.readWorktreeFile(workspaceId, 'worktree.txt'), 'updated-worktree');
  assert.equal(backend.readWorktreeFile(cloneId, 'worktree.txt'), 'clone-worktree');
  assert.equal(backend.readSidecarFile(workspaceId, 'sidecar.txt'), 'updated-sidecar');
  assert.equal(backend.readSidecarFile(cloneId, 'sidecar.txt'), 'clone-sidecar');
  assert.equal(backend.readHomeFile(workspaceId, 'home.txt'), 'updated-home');
  assert.equal(backend.readHomeFile(cloneId, 'home.txt'), 'clone-home');
  assert.equal(backend.readTempFile(workspaceId, 'temp.txt'), 'updated-temp');
  assert.equal(backend.readTempFile(cloneId, 'temp.txt'), 'clone-temp');

  assert.equal(backend.existsWorktreeFile(workspaceId, 'worktree.txt'), true);
  assert.equal(backend.existsWorktreeFile(cloneId, 'worktree.txt'), true);
  assert.equal(backend.existsSidecarFile(workspaceId, 'sidecar.txt'), true);
  assert.equal(backend.existsSidecarFile(cloneId, 'sidecar.txt'), true);
  assert.equal(backend.existsHomeFile(workspaceId, 'home.txt'), true);
  assert.equal(backend.existsHomeFile(cloneId, 'home.txt'), true);
  assert.equal(backend.existsTempFile(workspaceId, 'temp.txt'), true);
  assert.equal(backend.existsTempFile(cloneId, 'temp.txt'), true);

  assert.deepEqual(backend.listWorktreeFiles(cloneId, '.'), ['worktree.txt']);
  assert.deepEqual(backend.listSidecarFiles(cloneId, '.'), ['sidecar.txt']);
  assert.deepEqual(backend.listHomeFiles(cloneId, '.'), ['home.txt']);
  assert.deepEqual(backend.listTempFiles(cloneId, '.'), ['temp.txt']);
});
