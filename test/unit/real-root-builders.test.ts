import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  BUILDERS,
  buildFixture,
  type FixtureBuilderContext,
} from "../support/fixtureBuilders.js";
// Reach the mapping helper through the namespace so this file loads while it is being introduced.
import * as fixtureBuilders from "../support/fixtureBuilders.js";
import {
  contractCoverageRecords,
  installRunnerGitBackend,
  runnerGitSpawnCount,
} from "../support/testBackend.js";

function makeProductionContext(): FixtureBuilderContext {
  return {
    repoRoot: mkdtempSync(join(tmpdir(), "soda-real-root-builder-")),
    backend: installRunnerGitBackend("production"),
  };
}

function disposeContext(ctx: FixtureBuilderContext): void {
  rmSync(ctx.repoRoot, { recursive: true, force: true });
}

describe("real root builders", () => {
  it("A declares two canonical roots", () => {
    assert.equal(Object.hasOwn(BUILDERS, "real-root-default"), true);
    assert.equal(Object.hasOwn(BUILDERS, "real-root-autocrlf"), true);
    assert.equal(BUILDERS["real-root-default"].spawnBudget, 1);
    assert.equal(BUILDERS["real-root-autocrlf"].spawnBudget, 1);
  });

  it("B a root costs exactly one real git spawn", () => {
    const ctx = makeProductionContext();
    try {
      const before = runnerGitSpawnCount();
      buildFixture("real-root-default", ctx);
      assert.equal(runnerGitSpawnCount() - before, 1);
    } finally {
      disposeContext(ctx);
    }
  });

  it("C the root spawn is attributed", () => {
    const ctx = makeProductionContext();
    try {
      buildFixture("real-root-default", ctx);
      assert.equal(
        contractCoverageRecords().some(
          (r) => r.builder === "real-root-default" && r.argv[0] === "init",
        ),
        true,
      );
    } finally {
      disposeContext(ctx);
    }
  });

  it("D a second build of the same root in the same process spawns no git", () => {
    const ctx = makeProductionContext();
    const secondRoot = mkdtempSync(join(tmpdir(), "soda-real-root-builder-"));
    try {
      buildFixture("real-root-default", ctx);
      const before = runnerGitSpawnCount();
      buildFixture("real-root-default", {
        repoRoot: secondRoot,
        backend: ctx.backend,
      });
      assert.equal(runnerGitSpawnCount() - before, 0);
      assert.equal(existsSync(join(secondRoot, ".git")), true);
    } finally {
      disposeContext(ctx);
      rmSync(secondRoot, { recursive: true, force: true });
    }
  });

  it("E the autocrlf root carries the config without a config spawn", () => {
    const ctx = makeProductionContext();
    try {
      const before = runnerGitSpawnCount();
      buildFixture("real-root-autocrlf", ctx);
      assert.equal(runnerGitSpawnCount() - before, 1);
      const config = readFileSync(join(ctx.repoRoot, ".git", "config"), "utf8");
      assert.equal(config.includes("autocrlf"), true);
      assert.equal(config.includes("true"), true);
    } finally {
      disposeContext(ctx);
    }
  });

  it("F gitConfig maps to a canonical root name", () => {
    assert.equal(
      fixtureBuilders.rootNameForGitConfig({}),
      "real-root-default",
    );
    assert.equal(
      fixtureBuilders.rootNameForGitConfig(undefined),
      "real-root-default",
    );
    assert.equal(
      fixtureBuilders.rootNameForGitConfig({ "core.autocrlf": "true" }),
      "real-root-autocrlf",
    );
  });

  it("G an undeclared config shape is a loud error, never a silent unattributed fixture", () => {
    assert.throws(
      () => fixtureBuilders.rootNameForGitConfig({ "core.ignorecase": "true" }),
      /unknown canonical root/,
    );
  });
});
