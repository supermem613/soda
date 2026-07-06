import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { installGitInterlock } from "../../src/git/interlock.js";
import { resetLocalConfigCache } from "../../src/git/configCache.js";
import { testGitBackend } from "../support/testBackend.js";

function configCalls(calls: string[][]): string[][] {
  return calls.filter((args) => args[0] === "config");
}

describe("git interlock install (config spawn economy)", () => {
  it("issues exactly one core.hooksPath read and no write when the repo is already managed", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-interlock-install-"));
    const repo = path.join(dir, "repo");
    fs.mkdirSync(path.join(repo, ".git"), { recursive: true });

    resetLocalConfigCache();
    try {
      // First install on a fresh repo writes the managed core.hooksPath.
      installGitInterlock(repo);

      // Simulate a fresh sd process: the per-process snapshot starts cold, so
      // the next install re-reads local config once.
      resetLocalConfigCache();

      // Now the repo is already managed. A second install must confirm the
      // managed hooksPath with a single local-config read and issue no
      // redundant write and no second read.
      testGitBackend.drainCalls();
      installGitInterlock(repo);

      assert.deepEqual(configCalls(testGitBackend.drainCalls()), [["config", "--list", "--local", "-z"]]);
    } finally {
      resetLocalConfigCache();
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
