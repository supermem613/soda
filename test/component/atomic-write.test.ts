import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { atomicWriteFileSync, sweepStaleAtomicTemps } from "../../src/platform/atomicWrite.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { installMemFs } from "../support/memfs.js";

installMemFs();

test("atomicWriteFileSync retries transient renames and cleans temp", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "atomic-write-"));
  const target = path.join(root, "state.json");
  const backend = getHostFs();
  const originalRename = backend.renameSync.bind(backend);
  let attempts = 0;
  try {
    fs.writeFileSync(target, "old", "utf8");
    backend.renameSync = /* SAFETY: asserted as typeof backend.renameSync. */ ((from, to) => {
      attempts += 1;
      if (attempts < 3) {
        throw fsError("EPERM");
      }
      originalRename(from, to);
    }) as typeof backend.renameSync;

    atomicWriteFileSync(target, "new", { maxRenameAttempts: 3 });

    assert.equal(fs.readFileSync(target, "utf8"), "new");
    assert.equal(attempts, 3);
    assert.deepEqual(tempResidue(root), []);
  } finally {
    backend.renameSync = originalRename;
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("atomicWriteFileSync preserves the target and cleans temp after a permanent failure", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "atomic-write-"));
  const target = path.join(root, "state.json");
  const backend = getHostFs();
  const originalRename = backend.renameSync.bind(backend);
  try {
    fs.writeFileSync(target, "old", "utf8");
    backend.renameSync = /* SAFETY: asserted as typeof backend.renameSync. */ (() => {
      throw fsError("EINVAL");
    }) as typeof backend.renameSync;

    assert.throws(() => atomicWriteFileSync(target, "new"), { code: "EINVAL" });
    assert.equal(fs.readFileSync(target, "utf8"), "old");
    assert.deepEqual(tempResidue(root), []);
  } finally {
    backend.renameSync = originalRename;
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("sweepStaleAtomicTemps removes only stale matching residue within caps", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "atomic-sweep-"));
  try {
    const stale = path.join(root, "state.json.tmp.10.1000");
    const fresh = path.join(root, "state.json.tmp.10.9000");
    fs.writeFileSync(stale, "stale", "utf8");
    fs.writeFileSync(fresh, "fresh", "utf8");
    fs.utimesSync(stale, new Date(1000), new Date(1000));
    fs.utimesSync(fresh, new Date(9000), new Date(9000));

    const result = sweepStaleAtomicTemps(root, "state.json", {
      graceMs: 5_000,
      nowMs: 10_000,
      maxFiles: 10,
      maxBytes: 100,
    });

    assert.deepEqual(result, { scanned: 2, removed: 1, removedBytes: 5, capped: false });
    assert.equal(fs.existsSync(stale), false);
    assert.equal(fs.readFileSync(fresh, "utf8"), "fresh");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

function tempResidue(root: string): string[] {
  return fs.readdirSync(root).filter((name) => name.includes(".tmp."));
}

function fsError(code: string): NodeJS.ErrnoException {
  return Object.assign(new Error(code), { code });
}
