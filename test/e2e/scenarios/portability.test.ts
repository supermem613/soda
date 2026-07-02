// E2E scenarios for portability concerns.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function expectedGitAddBlob(r: TestRepo, rel: string): string {
  const scratchIndex = path.join(r.cwd, ".git", "soda-test-expected.index");
  try {
    fs.rmSync(scratchIndex, { force: true });
    let out = r.runGit(["read-tree", "HEAD"], { extraEnv: { GIT_INDEX_FILE: scratchIndex } });
    assert.equal(out.status, 0, out.stderr);
    out = r.runGit(["add", "--", rel], { extraEnv: { GIT_INDEX_FILE: scratchIndex } });
    assert.equal(out.status, 0, out.stderr);
    out = r.runGit(["rev-parse", `:${rel}`], { extraEnv: { GIT_INDEX_FILE: scratchIndex } });
    assert.equal(out.status, 0, out.stderr);
    return out.stdout.trim();
  } finally {
    fs.rmSync(scratchIndex, { force: true });
  }
}

describe("portability / autocrlf", () => {
  it("with core.autocrlf=true, submit stores the same blob git add would store", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.setGitConfig("core.autocrlf", "true");
      // Write CRLF bytes to the worktree (what a Windows editor would do).
      // Auto-discovery opens the changed file; submit promotes it.
      r.writeBytes("a.txt", Buffer.from("hello\r\nworld\r\n", "utf8"));
      const expectedBlob = expectedGitAddBlob(r, "a.txt");
      const sub = await r.runSd(["submit", "-d", "crlf"]);
      assert.equal(sub.status, 0, `submit failed under autocrlf=true: ${sub.stderr}`);
      const actualBlob = r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim();
      assert.equal(actualBlob, expectedBlob);
    } finally {
      r.destroy();
    }
  });
});

describe("portability / clean filter", () => {
  it("with a clean filter configured, submit stores the same blob git add would store", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const filterScript = "upper-filter.cjs";
      r.writeFile(
        filterScript,
        "process.stdin.on('data', c => process.stdout.write(c.toString().toUpperCase()));\n",
      );
      r.appendGitignore(filterScript);
      const filterCmd = `node ${filterScript}`;
      r.setGitConfig("filter.upper.clean", filterCmd);
      // Apply attribute to a.txt.
      fs.writeFileSync(path.join(r.cwd, ".gitattributes"), "a.txt filter=upper\n");
      r.runGit(["add", ".gitattributes"]);
      r.runGit(["commit", "-qm", "gitattrs"]);
      r.writeFile("a.txt", "lowercase\n");
      const expectedBlob = expectedGitAddBlob(r, "a.txt");
      const sub = await r.runSd(["submit", "-d", "filter-test"]);
      assert.equal(sub.status, 0, sub.stderr);
      const actualBlob = r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim();
      assert.equal(actualBlob, expectedBlob);
    } finally {
      r.destroy();
    }
  });
});

describe("portability / gpgsign", () => {
  it("with commit.gpgsign=true but no key, submit succeeds via commit-tree", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.setGitConfig("commit.gpgsign", "true");
      r.writeFile("a.txt", "edited\n");
      const sub = await r.runSd(["submit", "-d", "gpg-noop"]);
      // soda should be using `git commit-tree` (which ignores commit.gpgsign).
      // If submit fails because we touched `git commit`, that's a portability
      // bug to flag.
      assert.equal(sub.status, 0,
        `submit failed under gpgsign=true (likely calling git commit instead of commit-tree): ${sub.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("portability / global gitconfig isolation", () => {
  it("test repo never reads the developer's global gitconfig", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // Sanity: GIT_CONFIG_GLOBAL is set to a non-existent path in our env.
      // Inspect what the spawned git sees.
      const cfg = r.runGit(["config", "--global", "--list"]);
      // If we leaked the dev config, we'd get a non-empty list (alias.*, user.*).
      // With our isolation, the list should be empty or fail (file not found).
      assert.ok(cfg.stdout.trim() === "" || cfg.status !== 0,
        `developer global gitconfig leaked into test: stdout=${cfg.stdout}`);
    } finally {
      r.destroy();
    }
  });
});
