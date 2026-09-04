import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";

import { GritsGitBackend, type GritsGit } from "../../src/grits/backend.js";
import type { GritsPalContext } from "../../src/grits/types.js";
import { dispatchGitArgs } from "../../src/grits/dispatch.js";
import type { GitBackend, ProcResult, ProcRunOpts } from "../../src/platform/proc.js";

function buildDircV4Index(relPath: string, oid: Buffer): Buffer {
  const header = Buffer.alloc(12);
  header.write("DIRC", 0, 4, "ascii");
  header.writeUInt32BE(4, 4);
  header.writeUInt32BE(1, 8);
  const fixed = Buffer.alloc(62);
  fixed.writeUInt32BE(0o100644, 24);
  oid.copy(fixed, 40);
  fixed.writeUInt16BE(Math.min(relPath.length, 0x0fff), 60);
  const name = Buffer.concat([Buffer.from([0]), Buffer.from(`${relPath}\0`, "utf8")]);
  const checksum = Buffer.alloc(20);
  return Buffer.concat([header, fixed, name, checksum]);
}

function fakeInner(calls: string[][]): GitBackend {
  const run = (args: string[], _opts: ProcRunOpts): ProcResult => {
    calls.push(args);
    return { status: 0, stdout: Buffer.from("inner"), stderr: "" };
  };
  return {
    run,
    runAsync: async (args, opts) => run(args, opts),
    runStreamAsync: async (args, opts, onChunk) => {
      const result = run(args, opts);
      if (result.stdout.length > 0) {
        onChunk(result.stdout);
      }
      return { status: result.status, stderr: result.stderr };
    },
    readHead: () => ({ sha: null, ref: null }),
  };
}

describe("grits git dispatch", () => {
  it("maps porcelain v1 status to statusFull", () => {
    const mapped = dispatchGitArgs(
      ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
      "/repo",
    );
    assert.deepEqual(mapped, {
      kind: "pal",
      slot: "statusFull",
      context: { repositoryPath: "/repo" },
    });
  });

  it("maps porcelain v2 branch status to statusBranch", () => {
    const mapped = dispatchGitArgs(
      ["status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
      "/repo",
    );
    assert.equal(mapped?.kind, "pal");
    if (mapped?.kind === "pal") {
      assert.equal(mapped.slot, "statusBranch");
    }
  });

  it("maps config --list --show-origin -z to in-process config-list", () => {
    const mapped = dispatchGitArgs(["config", "--list", "--show-origin", "-z"], "/repo");
    assert.deepEqual(mapped, { kind: "config-list", localOnly: false });
  });

  it("maps ls-files -s to in-process index read", () => {
    assert.deepEqual(dispatchGitArgs(["ls-files", "-s"], "/repo"), { kind: "ls-files-s" });
  });

  it("leaves range rev-list --count unmapped", () => {
    assert.equal(dispatchGitArgs(["rev-list", "abc..def", "--count"], "/repo"), null);
  });
});

describe("grits git backend", () => {
  const dirs: string[] = [];
  afterEach(() => {
    for (const dir of dirs.splice(0)) {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it("serves status through git.statusFull and does not call inner", async () => {
    const innerCalls: string[][] = [];
    const seen: Array<GritsPalContext | undefined> = [];
    const git: GritsGit = {
      statusFull: async (context) => {
        seen.push(context);
        return " M src/a.ts\0";
      },
    };
    const warnings: string[] = [];
    const backend = new GritsGitBackend(fakeInner(innerCalls), git, (line) => warnings.push(line));
    const result = await backend.runAsync(
      ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
      { cwd: "/repo" },
    );

    assert.equal(result.status, 0);
    assert.equal(result.stdout.toString("utf8"), " M src/a.ts\0");
    assert.deepEqual(innerCalls, []);
    assert.deepEqual(warnings, []);
    assert.deepEqual(seen, [{ repositoryPath: "/repo" }]);
  });

  it("writes stderr and falls back when a PAL slot throws", async () => {
    const innerCalls: string[][] = [];
    const git: GritsGit = {
      statusFull: async () => {
        throw new Error("index is packed");
      },
    };
    const warnings: string[] = [];
    const backend = new GritsGitBackend(fakeInner(innerCalls), git, (line) => warnings.push(line));
    const result = await backend.runAsync(
      ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
      { cwd: "/repo" },
    );

    assert.equal(result.stdout.toString("utf8"), "inner");
    assert.deepEqual(innerCalls, [
      ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    ]);
    assert.deepEqual(warnings, ["soda: grits: statusFull: index is packed\n"]);
  });

  it("writes stderr and falls back when argv has no PAL slot", async () => {
    const innerCalls: string[][] = [];
    const warnings: string[] = [];
    const backend = new GritsGitBackend(fakeInner(innerCalls), {}, (line) => warnings.push(line));
    const result = await backend.runAsync(["rev-list", "abc..def", "--count"], { cwd: "/repo" });

    assert.equal(result.stdout.toString("utf8"), "inner");
    assert.deepEqual(innerCalls, [["rev-list", "abc..def", "--count"]]);
    assert.deepEqual(warnings, ["soda: grits: no PAL slot for git rev-list abc..def --count\n"]);
  });

  it("reads ls-files -s from a version-4 linked worktree index without calling inner", () => {
    const repoRoot = mkdtempSync(join(tmpdir(), "sd-grits-ls-files-v4-"));
    dirs.push(repoRoot);
    const gitDir = mkdtempSync(join(tmpdir(), "sd-grits-ls-files-v4-gitdir-"));
    dirs.push(gitDir);
    writeFileSync(join(repoRoot, ".git"), `gitdir: ${gitDir}\n`, "utf8");
    writeFileSync(join(gitDir, "index"), buildDircV4Index("src/a.ts", Buffer.alloc(20, 7)));
    const innerCalls: string[][] = [];
    const warnings: string[] = [];
    const backend = new GritsGitBackend(fakeInner(innerCalls), {}, (line) => warnings.push(line));
    const result = backend.run(["ls-files", "-s"], { cwd: repoRoot });

    assert.equal(result.status, 0);
    assert.match(result.stdout.toString("utf8"), /^100644 0707070707070707070707070707070707070707 0\tsrc\/a\.ts\n$/);
    assert.deepEqual(innerCalls, []);
    assert.deepEqual(warnings, []);
  });

  it("reads ls-files -s from a linked worktree index without calling inner", () => {
    const repoRoot = mkdtempSync(join(tmpdir(), "sd-grits-ls-files-"));
    dirs.push(repoRoot);
    const gitDir = mkdtempSync(join(tmpdir(), "sd-grits-ls-files-gitdir-"));
    dirs.push(gitDir);
    writeFileSync(join(repoRoot, ".git"), `gitdir: ${gitDir}\n`, "utf8");
    const fixtureIndex = join(process.cwd(), "test", "fixtures", "case-collision-seed", "dot-git", "index");
    copyFileSync(fixtureIndex, join(gitDir, "index"));
    const innerCalls: string[][] = [];
    const warnings: string[] = [];
    const backend = new GritsGitBackend(fakeInner(innerCalls), {}, (line) => warnings.push(line));
    const result = backend.run(["ls-files", "-s"], { cwd: repoRoot });

    assert.equal(result.status, 0);
    assert.match(result.stdout.toString("utf8"), /\t/);
    assert.deepEqual(innerCalls, []);
    assert.deepEqual(warnings, []);
  });

  it("reads config --list from files without calling inner", () => {
    const repoRoot = mkdtempSync(join(tmpdir(), "sd-grits-config-list-"));
    dirs.push(repoRoot);
    mkdirSync(join(repoRoot, ".git"));
    writeFileSync(join(repoRoot, ".git", "HEAD"), "ref: refs/heads/main\n");
    writeFileSync(
      join(repoRoot, ".git", "config"),
      "[user]\n\tname = Grits User\n\temail = grits@example.com\n",
      "utf8",
    );
    const innerCalls: string[][] = [];
    const warnings: string[] = [];
    const backend = new GritsGitBackend(fakeInner(innerCalls), {}, (line) => warnings.push(line));
    const result = backend.run(["config", "--list", "--show-origin", "-z"], { cwd: repoRoot });

    assert.equal(result.status, 0);
    assert.match(result.stdout.toString("utf8"), /user\.name\nGrits User/);
    assert.deepEqual(innerCalls, []);
    assert.deepEqual(warnings, []);
  });

  it("streams statusFull as one chunk", async () => {
    const innerCalls: string[][] = [];
    const git: GritsGit = {
      statusFull: async () => "?? new.txt\0",
    };
    const backend = new GritsGitBackend(fakeInner(innerCalls), git, () => {
      throw new Error("unexpected warn");
    });
    const chunks: string[] = [];
    const result = await backend.runStreamAsync(
      ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
      { cwd: "/repo" },
      (chunk) => {
        chunks.push(chunk.toString("utf8"));
      },
    );

    assert.equal(result.status, 0);
    assert.deepEqual(chunks, ["?? new.txt\0"]);
    assert.deepEqual(innerCalls, []);
  });
});
