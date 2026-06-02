import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { sodaHome, repoIdFor, clonePrefix, findRepoRoot } from "../../src/sidecar/paths.js";

describe("paths", () => {
  it("sodaHome uses os.homedir()/.sd", () => {
    assert.equal(sodaHome(), path.join(os.homedir(), ".sd"));
  });

  it("repoIdFor is stable SHA1 for a given path", () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "soda-paths-"));
    try {
      const id1 = repoIdFor(tmp);
      const id2 = repoIdFor(tmp);
      assert.equal(id1, id2);
      assert.match(id1, /^[0-9a-f]{40}$/);
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("clonePrefix is first 4 hex chars", () => {
    assert.equal(clonePrefix("abcd1234567890"), "abcd");
  });

  it("findRepoRoot walks up to .git directory", () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "soda-paths-"));
    try {
      fs.mkdirSync(path.join(tmp, ".git"));
      fs.mkdirSync(path.join(tmp, "sub", "deep"), { recursive: true });
      const found = findRepoRoot(path.join(tmp, "sub", "deep"));
      assert.equal(fs.realpathSync(found), fs.realpathSync(tmp));
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("findRepoRoot throws SodaError when not in a repo", () => {
    const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "soda-paths-not-"));
    try {
      assert.throws(() => findRepoRoot(tmp));
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
