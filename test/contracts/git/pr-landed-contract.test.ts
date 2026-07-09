import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import * as plumbing from "../../../src/git/plumbing.js";
import { runGitCard, type GitCardDefinition, type GitCardRunContext } from "./harness.js";

function configureUser(ctx: GitCardRunContext): void {
  assert.equal(ctx.runCommand(["config", "--local", "user.name", "Contract Card"]).status, 0, "user.name should be configured");
  assert.equal(ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]).status, 0, "user.email should be configured");
}

describe("git contract cards", () => {
  it("detects squash landed work without source tip ancestry", { concurrency: true }, async () => {
    let sourceTip = "";
    let targetTip = "";
    let detected: boolean | null = null;

    const card: GitCardDefinition = {
      name: "pr-landed-squash-detection",
      setup: async (ctx) => {
        configureUser(ctx);
        ctx.writeFile("app.txt", "base\n");
        assert.equal(ctx.runCommand(["add", "app.txt"]).status, 0, "the base file should stage");
        assert.equal(ctx.runCommand(["commit", "-m", "base"]).status, 0, "the base commit should succeed");
        assert.equal(ctx.runCommand(["branch", "-M", "main"]).status, 0, "the default branch should be renamed to main");

        assert.equal(ctx.runCommand(["checkout", "-b", "review"]).status, 0, "the review branch should be created");
        ctx.writeFile("app.txt", "review\n");
        assert.equal(ctx.runCommand(["add", "app.txt"]).status, 0, "the review edit should stage");
        assert.equal(ctx.runCommand(["commit", "-m", "review change"]).status, 0, "the review commit should succeed");
        sourceTip = ctx.runCommand(["rev-parse", "HEAD"]).stdout.trim();

        assert.equal(ctx.runCommand(["checkout", "main"]).status, 0, "the main branch should be restored");
        ctx.writeFile("app.txt", "review\n");
        assert.equal(ctx.runCommand(["add", "app.txt"]).status, 0, "the squash edit should stage");
        assert.equal(ctx.runCommand(["commit", "-m", "squash review"]).status, 0, "the squash commit should succeed");
        targetTip = ctx.runCommand(["rev-parse", "HEAD"]).stdout.trim();

        assert.equal(ctx.runCommand(["merge-base", "--is-ancestor", sourceTip, targetTip]).status, 1, "the landed squash must not preserve source-tip ancestry");

        const detect = (plumbing as unknown as {
          isLandedByPatchEquivalence?: (upstream: string, head: string, cwd: string) => boolean;
        }).isLandedByPatchEquivalence;
        assert.equal(typeof detect, "function", "git plumbing should export squash/rebase landed detection");
        detected = detect!(targetTip, sourceTip, ctx.repoRoot);
      },
      commands: [],
      sideEffects: [
        {
          name: "patch-equivalent landed detection succeeds",
          assert: () => {
            assert.ok(sourceTip.length > 0, "the review source tip should be recorded");
            assert.ok(targetTip.length > 0, "the landed target tip should be recorded");
            assert.equal(detected, true, "the helper should prove the squash-landed work is already represented in the target history");
          },
        },
      ],
    };

    const result = await runGitCard(card);
    assert.ok(result.metadata.gitVersion, "contract cards should report the production git version");
  });
});
