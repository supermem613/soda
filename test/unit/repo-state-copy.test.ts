import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildFixture, type FixtureBuilderContext } from "../support/fixtureBuilders.js";
import {
  installRunnerGitBackend,
  runnerGitSpawnCount,
} from "../support/testBackend.js";

describe("production fixture state copying", () => {
  it("copies a canonical fixture without spawning git", () => {
    const source: FixtureBuilderContext = {
      repoRoot: mkdtempSync(join(tmpdir(), "soda-fixture-source-")),
      backend: installRunnerGitBackend("production"),
    };
    const target: FixtureBuilderContext = {
      repoRoot: mkdtempSync(join(tmpdir(), "soda-fixture-target-")),
      backend: source.backend,
    };

    try {
      buildFixture("bare-init", source);
      const beforeClone = runnerGitSpawnCount();

      buildFixture("bare-init", target);

      assert.equal(runnerGitSpawnCount(), beforeClone);
      assert.equal(statSync(join(target.repoRoot, ".git")).isDirectory(), true);
      assert.equal(existsSync(join(target.repoRoot, "hello.txt")), true);
    } finally {
      rmSync(source.repoRoot, { recursive: true, force: true });
      rmSync(target.repoRoot, { recursive: true, force: true });
    }
  });
});
