import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { fs } from "../../src/platform/hostFs.js";
import {
  isLockHeld,
  LOCK_STALE_MS,
  SUBMIT_LOCK_STALE_MS,
  withLock,
} from "../../src/workspace/locks.js";

// A submit that hashes gigabytes holds submit-atomic for minutes. The default
// 30s stale window let a concurrent submit steal the lock and corrupt the
// atomic invariant, so submit-atomic uses a wider window. The wider window is
// only sound if every consumer of the lock's held-state, in particular the
// self-heal probe, measures staleness against the SAME window. These tests pin
// that the submit window is genuinely wider than the default and that the probe
// honours the window it is given rather than a hard-coded 30s.

test("SUBMIT_LOCK_STALE_MS is wider than the default lock stale window", () => {
  assert.ok(
    SUBMIT_LOCK_STALE_MS > LOCK_STALE_MS,
    `submit-atomic must tolerate a longer hold than the default ${LOCK_STALE_MS}ms window`,
  );
});

test("isLockHeld measures staleness against the window it is given", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "submit-lock-stale-"));
  try {
    // Reconstruct a held lock whose backing marker is 5s old. proper-lockfile
    // keys held-ness off the mtime of `<lockTarget>.lock`, and isLockHeld only
    // probes once the `.lock` sentinel exists.
    fs.writeFileSync(path.join(dir, ".lock"), "");
    const marker = path.join(dir, ".lock.lock");
    fs.mkdirSync(marker);
    const fiveSecondsAgo = new Date(Date.now() - 5_000);
    fs.utimesSync(marker, fiveSecondsAgo, fiveSecondsAgo);

    // A 5s-old lock is stale under a 3s window and still held under a 10s one.
    // A probe that ignored its window and used the default 30s would report the
    // lock held in both cases.
    assert.equal(
      await isLockHeld(dir, 3_000),
      false,
      "a 5s-old lock must read as free under a 3s stale window",
    );
    assert.equal(
      await isLockHeld(dir, 10_000),
      true,
      "a 5s-old lock must read as held under a 10s stale window",
    );
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("withLock reclaims a stale Rust lease before proper-lockfile acquisition", async () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "submit-lock-rust-lease-"));
  try {
    fs.writeFileSync(path.join(dir, ".lock"), "");
    const lease = path.join(dir, ".lock.lock");
    fs.mkdirSync(lease);
    fs.writeFileSync(path.join(lease, "owner"), "rust-owner");
    fs.writeFileSync(path.join(lease, "heartbeat"), String(Date.now() - 10_000));

    let acquired = false;
    await withLock(
      dir,
      async () => {
        acquired = true;
      },
      { stale: 1_000 },
    );

    assert.equal(acquired, true);
    assert.equal(fs.existsSync(lease), false, "release removes the replacement TypeScript lease");
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
