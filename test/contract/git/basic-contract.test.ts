import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { runGitCardAgainstBackends, type GitCardDefinition } from "./harness.js";

const minimalCommitCard: GitCardDefinition = {
  name: "minimal-commit",
  setup: async (ctx) => {
    ctx.writeFile("hello.txt", "hello\n");
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  commands: [
    { args: ["add", "hello.txt"], expectStatus: 0 },
    { args: ["commit", "-m", "initial"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "committed content is visible at HEAD",
      assert: (ctx) => {
        const head = ctx.runCommand(["rev-parse", "HEAD"]);
        assert.equal(head.status, 0, "HEAD should resolve");
        assert.ok(head.stdout.trim().length > 0, "HEAD should point at a commit");
      },
    },
    {
      name: "working tree is clean after the commit",
      assert: (ctx) => {
        const status = ctx.runCommand(["status", "--short"]);
        assert.equal(status.status, 0, "status should run");
        assert.equal(status.stdout, "", "working tree should be clean");
      },
    },
  ],
};

const basicSideEffectCard: GitCardDefinition = {
  name: "basic-side-effects",
  setup: async (ctx) => {
    ctx.writeFile("hello.txt", "hello\n");
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  commands: [
    { args: ["init", "--quiet"], expectStatus: 0 },
    { args: ["add", "hello.txt"], expectStatus: 0 },
    { args: ["commit", "-m", "initial"], expectStatus: 0 },
    { args: ["rev-parse", "HEAD"], expectStatus: 0 },
    { args: ["ls-tree", "-r", "HEAD"], expectStatus: 0 },
    { args: ["show", "HEAD:hello.txt"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "HEAD resolves to a symbolic ref that points at the same commit",
      assert: (ctx) => {
        const headRef = ctx.runCommand(["symbolic-ref", "HEAD"]);
        assert.equal(headRef.status, 0, "HEAD should have a symbolic ref");
        assert.ok(headRef.stdout.trim().startsWith("refs/heads/"), "HEAD should point at a local branch ref");

        const headCommit = ctx.runCommand(["rev-parse", "HEAD"]);
        assert.equal(headCommit.status, 0, "HEAD should resolve to a commit");

        const refCommit = ctx.runCommand(["rev-parse", headRef.stdout.trim()]);
        assert.equal(refCommit.status, 0, "the symbolic ref should resolve to a commit");
        assert.equal(refCommit.stdout.trim(), headCommit.stdout.trim(), "HEAD ref and HEAD commit should match");
      },
    },
    {
      name: "the committed tree contains the file entry",
      assert: (ctx) => {
        const lsTree = ctx.runCommand(["ls-tree", "-r", "HEAD"]);
        assert.equal(lsTree.status, 0, "ls-tree should run against HEAD");
        assert.ok(lsTree.stdout.includes("hello.txt"), "the committed tree should include hello.txt");
      },
    },
    {
      name: "the blob content matches the original file bytes",
      assert: (ctx) => {
        const show = ctx.runCommand(["show", "HEAD:hello.txt"]);
        assert.equal(show.status, 0, "show should read the committed blob");
        assert.equal(show.stdout, "hello\n", "the committed blob should preserve the file content");
      },
    },
    {
      name: "the worktree still exposes the committed bytes",
      assert: (ctx) => {
        const contents = ctx.readFile("hello.txt");
        const expected = Buffer.from("hello\n", "utf8");
        const actual = Buffer.from(contents, "utf8");
        assert.ok(actual.equals(expected), "the worktree should still contain the committed bytes");
      },
    },
  ],
};

describe("git contract cards", () => {
  it("runs a minimal card against real git and MemoryPal", async () => {
    const results = await runGitCardAgainstBackends(minimalCommitCard);
    assert.equal(results.length, 2, "a card should run for each backend");
    const backends = results.map((result) => result.backend).sort();
    assert.deepEqual(backends, ["memory", "real-git"], "the card should run against both backends");

    for (const result of results) {
      assert.ok(result.commands.length >= 2, `${result.backend} should run at least the card commands`);
      assert.equal(result.commands.at(-1)?.status, 0, `${result.backend} should complete the commit command`);
      if (result.backend === "real-git") {
        assert.ok(result.metadata.gitVersion, "real-git runs should capture a git version");
      }
    }
  });

  it("runs a side-effect card and compares committed command output", async () => {
    const results = await runGitCardAgainstBackends(basicSideEffectCard);
    assert.equal(results.length, 2, "the side-effect card should run for each backend");

    for (const result of results) {
      assert.equal(result.commands.length, 6, `${result.backend} should run the full card command sequence`);
      const [initCommand, addCommand, commitCommand, revParseCommand, lsTreeCommand, showCommand] = result.commands;

      assert.equal(initCommand.status, 0, `${result.backend} should initialize the repo`);
      assert.equal(addCommand.status, 0, `${result.backend} should stage the file`);
      assert.equal(commitCommand.status, 0, `${result.backend} should commit the file`);
      assert.equal(revParseCommand.status, 0, `${result.backend} should resolve HEAD`);
      assert.equal(lsTreeCommand.status, 0, `${result.backend} should inspect the committed tree`);
      assert.equal(showCommand.status, 0, `${result.backend} should show the blob content`);

      assert.ok(revParseCommand.stdout.trim().length > 0, `${result.backend} should return a commit SHA from rev-parse`);
      assert.ok(lsTreeCommand.stdout.includes("hello.txt"), `${result.backend} should list hello.txt in the tree`);
      assert.equal(showCommand.stdout, "hello\n", `${result.backend} should show the committed blob content`);
    }
  });
});
