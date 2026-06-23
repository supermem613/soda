import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { repoWorkspaceDir, clonePrefixFor, findRepoRoot, ensureSdExcluded } from "../../src/workspace/paths.js";

function tmpRepo(): string {
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-paths-")));
  fs.mkdirSync(path.join(tmp, ".git"));
  return tmp;
}

describe("paths", () => {
  it("repoWorkspaceDir is <root>/.sd for a primary repo", () => {
    const tmp = tmpRepo();
    try {
      assert.equal(repoWorkspaceDir(tmp), path.join(tmp, ".sd"));
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("clonePrefixFor uses the first four hex of the first commit", () => {
    assert.equal(clonePrefixFor("abcd1234567890", "/anything"), "abcd");
  });

  it("clonePrefixFor falls back to a stable hash of the repo root when unborn", () => {
    const a = clonePrefixFor(null, "/repos/x");
    const b = clonePrefixFor(null, "/repos/x");
    assert.equal(a, b, "stable for a given root");
    assert.match(a, /^[0-9a-f]{4}$/);
  });

  it("ensureSdExcluded adds /.sd/ to .git/info/exclude idempotently", () => {
    const tmp = tmpRepo();
    try {
      ensureSdExcluded(tmp);
      const excludePath = path.join(tmp, ".git", "info", "exclude");
      const first = fs.readFileSync(excludePath, "utf8");
      assert.match(first, /^\/\.sd\/$/m, "exclude pins /.sd/");

      ensureSdExcluded(tmp); // second call must not duplicate
      const second = fs.readFileSync(excludePath, "utf8");
      const count = second.split(/\r?\n/).filter((l) => l.trim() === "/.sd/").length;
      assert.equal(count, 1, "the /.sd/ line is written exactly once");
    } finally {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("findRepoRoot walks up to .git directory", () => {
    const tmp = tmpRepo();
    try {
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
