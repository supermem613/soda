import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  BUILDERS,
  buildFixture,
  type FixtureBuilderContext,
} from "../support/fixtureBuilders.js";
import type { GitBackend } from "../../src/platform/proc.js";

type RecordedRun = {
  argv: string[];
  cwd: string;
};

type StubBackend = GitBackend & {
  calls: RecordedRun[];
};

function makeStubBackend(): StubBackend {
  const calls: RecordedRun[] = [];
  const backend = {
    calls,
    run(args: string[], { cwd }: { cwd: string }) {
      calls.push({ argv: [...args], cwd });
      mkdirSync(join(cwd, ".git"), { recursive: true });
      return { status: 0, stdout: Buffer.alloc(0), stderr: "" };
    },
    readHead() {
      return { sha: null, ref: null };
    },
  };
  return /* SAFETY: asserted as StubBackend. */ backend as StubBackend;
}

function makeContext(repoRoot: string, backend: StubBackend): FixtureBuilderContext {
  return { repoRoot, backend };
}

function makeTempRoot(): string {
  return mkdtempSync(join(tmpdir(), "soda-root-cache-"));
}

function removeRoots(roots: readonly string[]): void {
  for (const root of roots) {
    rmSync(root, { recursive: true, force: true });
  }
}

function assertDefaultConfig(config: string): void {
  assert.equal(config.includes('[user]\n\tname = "Contract Card"\n'), true);
  assert.equal(config.includes('[user]\n\temail = "contract@example.com"\n'), true);
  assert.equal(config.includes('[maintenance]\n\tauto = "false"\n'), true);
  assert.equal(config.includes('[gc]\n\tauto = "0"\n'), true);
}

describe("fixture builder root cache", () => {
  it("a second canonical root construction spawns no git", () => {
    const roots: string[] = [];
    const backendOne = makeStubBackend();
    const backendTwo = makeStubBackend();
    const defaultRoot: keyof typeof BUILDERS = "real-root-default";
    try {
      const rootOne = makeTempRoot();
      roots.push(rootOne);
      buildFixture(defaultRoot, makeContext(rootOne, backendOne));

      const rootTwo = makeTempRoot();
      roots.push(rootTwo);
      buildFixture(defaultRoot, makeContext(rootTwo, backendTwo));

      const runs = [...backendOne.calls, ...backendTwo.calls];
      assert.equal(runs.length, 1);
      assert.deepEqual(
        runs.map((run) => run.argv),
        [["init", "-q"]],
      );
    } finally {
      removeRoots(roots);
    }
  });

  it("the cached root is not owned by any caller", () => {
    const roots: string[] = [];
    const backendOne = makeStubBackend();
    const backendThree = makeStubBackend();
    const defaultRoot: keyof typeof BUILDERS = "real-root-default";
    try {
      const rootOne = makeTempRoot();
      roots.push(rootOne);
      buildFixture(defaultRoot, makeContext(rootOne, backendOne));
      rmSync(rootOne, { recursive: true, force: true });

      const rootThree = makeTempRoot();
      roots.push(rootThree);
      buildFixture(defaultRoot, makeContext(rootThree, backendThree));

      assert.equal(backendThree.calls.length, 0);
      assertDefaultConfig(
        readFileSync(join(rootThree, ".git", "config"), "utf8"),
      );
    } finally {
      removeRoots(roots);
    }
  });

  it("a copied root matches a freshly built one", () => {
    const roots: string[] = [];
    const backendFour = makeStubBackend();
    const autocrlfRoot: keyof typeof BUILDERS = "real-root-autocrlf";
    try {
      const rootFour = makeTempRoot();
      roots.push(rootFour);
      buildFixture(autocrlfRoot, makeContext(rootFour, backendFour));

      const config = readFileSync(join(rootFour, ".git", "config"), "utf8");
      assert.equal(config.includes('[core]\n\tautocrlf = "true"\n'), true);
      assertDefaultConfig(config);
    } finally {
      removeRoots(roots);
    }
  });
});
