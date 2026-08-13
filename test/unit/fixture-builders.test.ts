// A canonical builder owns the ROOT fixture: initialization, fixture identity, and base configuration including autocrlf on or off; a SEEDED builder additionally owns its fixed seed file name and commit message. Per-test content file names, bytes, and commit messages remain caller-owned because in test/contracts/materialize/materialize-eol.test.ts the file named f.txt and its CRLF bytes are the contract under test, not avoidable setup variance.
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  BUILDERS,
  buildFixture,
  type FixtureBuilderContext,
} from "../support/fixtureBuilders.js";
import {
  contractCoverageRecords,
  installRunnerGitBackend,
  runnerGitSpawnCount,
  testGitBackend,
} from "../support/testBackend.js";

const BUILDER_NAMES = Object.keys(BUILDERS) as Array<keyof typeof BUILDERS>;
type CanonicalBuilder = (typeof BUILDERS)[keyof typeof BUILDERS];
type SeededBuilder = Extract<CanonicalBuilder, { seedFileName: string }>;

// A builder that omits `seeded` is seeded, so an absent flag and an explicit true
// must narrow identically; this is a type predicate so the seeded-only assertions
// below can reach seedFileName and commitMessage.
const isSeeded = (builder: CanonicalBuilder): builder is SeededBuilder =>
  !("seeded" in builder) || builder.seeded !== false;
const FIXED_IDENTITY = {
  name: "Contract Card",
  email: "contract@example.com",
};

function makeContext(): FixtureBuilderContext {
  return {
    repoRoot: mkdtempSync(join(tmpdir(), "soda-fixture-builder-")),
    backend: installRunnerGitBackend("memory"),
  };
}

function makeProductionContext(): FixtureBuilderContext {
  return {
    repoRoot: mkdtempSync(join(tmpdir(), "soda-fixture-builder-")),
    backend: installRunnerGitBackend("production"),
  };
}

function disposeContext(ctx: FixtureBuilderContext): void {
  rmSync(ctx.repoRoot, { recursive: true, force: true });
}

describe("canonical fixture builders", () => {
  it("every canonical builder declares a fixed seed name, a fixed commit message and a spawn budget it exactly meets", () => {
    for (const name of BUILDER_NAMES) {
      const builder = BUILDERS[name];
      if (!isSeeded(builder)) {
        continue;
      }

      assert.equal(Object.hasOwn(builder, "seedFileName"), true);
      assert.equal(builder.seedFileName, "hello.txt");
      assert.equal(Object.hasOwn(builder, "commitMessage"), true);
      assert.equal(builder.commitMessage, "initial");
      assert.deepEqual(builder.identity, FIXED_IDENTITY);
      assert.equal(typeof builder.spawnBudget, "number");
      assert.equal(Number.isInteger(builder.spawnBudget), true);

      const ctx = makeContext();
      try {
        const before = runnerGitSpawnCount();
        buildFixture(name, ctx);
        assert.equal(
          runnerGitSpawnCount() - before,
          builder.spawnBudget,
          `${name} must use its declared git spawn budget`,
        );
      } finally {
        disposeContext(ctx);
      }
    }
  });

  it("root builders declare no seed file name or commit message", () => {
    for (const name of BUILDER_NAMES) {
      const builder = BUILDERS[name];
      if (isSeeded(builder)) {
        continue;
      }

      assert.equal(Object.hasOwn(builder, "seedFileName"), false);
      assert.equal(Object.hasOwn(builder, "commitMessage"), false);
    }
  });

  it("contains the bare-init and identity-config dominant git prefixes", () => {
    assert.ok(Object.hasOwn(BUILDERS, "bare-init"));
    assert.ok(Object.hasOwn(BUILDERS, "identity-config"));
    assert.deepEqual(BUILDERS["bare-init"].gitPrefix, [["init", "-q"]]);
    assert.deepEqual(BUILDERS["identity-config"].gitPrefix, [
      ["init"],
      ["config", "--local", "user.name", "Contract Card"],
      ["config", "--local", "user.email", "contract@example.com"],
    ]);

    const ctx = makeContext();
    try {
      buildFixture("bare-init", ctx);
    } finally {
      disposeContext(ctx);
    }
  });

  it("reuses cloneRepoState without additional git spawns on a second build", () => {
    for (const name of BUILDER_NAMES) {
      const builder = BUILDERS[name];
      if (!isSeeded(builder)) {
        continue;
      }
      const ctx = makeContext();
      try {
        buildFixture(name, ctx);
        const afterFirstBuild = runnerGitSpawnCount();
        testGitBackend.drainCalls();

        buildFixture(name, ctx);

        assert.equal(runnerGitSpawnCount(), afterFirstBuild);
        assert.deepEqual(testGitBackend.drainCalls(), []);
      } finally {
        disposeContext(ctx);
      }
    }
  });

  it("attributes every builder git call to its sanctioned setup scope", () => {
    // One production sample proves the builder-name tag path. Memory already
    // locks every seeded builder's spawn budget; dual production builds paid
    // pure exclusive wall without extra attribution surface.
    const name = "identity-config" as const;
    const ctx = makeProductionContext();
    try {
      const before = contractCoverageRecords().length;
      buildFixture(name, ctx);
      const records = contractCoverageRecords().slice(before);

      assert.ok(records.length > 0, `${name} must issue recorded git calls`);
      assert.equal(records.every((record) => record.builder === name), true);
    } finally {
      disposeContext(ctx);
    }
  });
});
