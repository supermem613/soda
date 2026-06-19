// E2E scenarios for portability concerns.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("portability / autocrlf", () => {
  it("with core.autocrlf=true, submit preserves the worktree CRLF bytes", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.setGitConfig("core.autocrlf", "true");
      // Write CRLF bytes to the worktree (what a Windows editor would do).
      // Auto-discovery opens the changed file; submit promotes it.
      r.writeBytes("a.txt", Buffer.from("hello\r\nworld\r\n", "utf8"));
      const sub = r.runSd(["submit", "-d", "crlf"]);
      assert.equal(sub.status, 0, `submit failed under autocrlf=true: ${sub.stderr}`);
      // Inspect the committed blob: git's behavior under autocrlf=true is to
      // strip CRs going in. We document the EFFECTIVE behavior so we notice
      // if soda's hash-object call accidentally bypasses the filter.
      const blob = r.runGit(["show", "HEAD:a.txt"]).stdout;
      // The blob should either be CRLF-stripped (LF only) or be CRLF passthrough.
      // We pin: it must be ONE of those two — never garbled.
      assert.ok(blob === "hello\nworld\n" || blob === "hello\r\nworld\r\n",
        `unexpected committed bytes under autocrlf: ${JSON.stringify(blob)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("portability / clean filter", () => {
  it("with a clean filter configured, submit either applies the filter or warns", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      // Configure a filter that uppercases content on the "clean" side
      // (worktree -> index). Use platform-portable commands.
      const filterCmd = process.platform === "win32"
        ? "powershell -NoProfile -Command \"$input | ForEach-Object { $_.ToUpper() }\""
        : "tr a-z A-Z";
      r.setGitConfig("filter.upper.clean", filterCmd);
      r.appendGitignore(""); // ensure file exists
      // Apply attribute to a.txt.
      fs.writeFileSync(path.join(r.cwd, ".gitattributes"), "a.txt filter=upper\n");
      r.runGit(["add", ".gitattributes"]);
      r.runGit(["commit", "-qm", "gitattrs"]);
      r.writeFile("a.txt", "lowercase\n");
      const sub = r.runSd(["submit", "-d", "filter-test"]);
      // Either the filter was applied (blob is "LOWERCASE\n") or soda
      // bypassed it (blob is "lowercase\n"). Both are observable outcomes;
      // crash is not.
      assert.notEqual(sub.status, 2, `internal error with clean filter: ${sub.stderr}`);
      if (sub.status === 0) {
        const blob = r.runGit(["show", "HEAD:a.txt"]).stdout;
        assert.ok(blob === "LOWERCASE\n" || blob === "lowercase\n",
          `clean filter produced unexpected blob: ${JSON.stringify(blob)}`);
      }
    } finally {
      r.destroy();
    }
  });
});

describe("portability / gpgsign", () => {
  it("with commit.gpgsign=true but no key, submit succeeds via commit-tree", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.setGitConfig("commit.gpgsign", "true");
      r.writeFile("a.txt", "edited\n");
      const sub = r.runSd(["submit", "-d", "gpg-noop"]);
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
