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
