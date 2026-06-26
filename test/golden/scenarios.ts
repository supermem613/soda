// Golden corpus scenario catalog. Each scenario:
//   - has a stable `name` used as the on-disk corpus directory
//   - sets up a fresh TestRepo deterministically
//   - runs a single sd command
//   - returns { repo, result } so the runner can normalize and compare
//
// Add new scenarios by appending here. After adding a new scenario, capture
// its expected output by running:
//   node scripts/update-goldens.mjs <scenario-name>

import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { TestRepo, type RunResult } from "../e2e/harness.js";

export interface ScenarioResult {
  repo: TestRepo;
  result: RunResult;
}

// --- Shared deterministic setups (copied from the matching e2e tests) ---------

/**
 * Produce a single edit/edit carried conflict on conf.txt and stay on the
 * stream. Mirrors makeConflict in test/e2e/scenarios/conflicts-cmd.test.ts so
 * the goldened `conflicts` / `resolve` output matches a known-good setup.
 */
function makeConflict(r: TestRepo): void {
  r.runSd(["stream", "feature-x"]);
  r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
  r.runSd(["submit", "-d", "stream edit"]);

  r.runSd(["stream", "default"]);
  r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
  r.runSd(["submit", "-d", "main edit"]);

  r.runSd(["stream", "feature-x"]);
  fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
  r.runSd(["pull"]);
}

/**
 * Build two local streams that diverge on the same line over a common base and
 * leave the worktree on feature-b. Mirrors divergentStreams in
 * test/e2e/scenarios/merge-stream.test.ts.
 */
function divergentStreams(r: TestRepo): void {
  r.runSd(["stream", "feature-a"]);
  r.open("edit", ["conf.txt"], { content: "AAA\n" });
  r.runSd(["submit", "-d", "a edit"]);

  r.runSd(["stream", "default"]);
  r.runSd(["stream", "feature-b"]);
  r.open("edit", ["conf.txt"], { content: "BBB\n" });
  r.runSd(["submit", "-d", "b edit"]);
}

/**
 * Create a bare remote inside the repo (gitignored so auto-discovery never
 * opens its objects), wire it as origin, and publish the seeded main. Keeping
 * the remote under <CWD> means any path the network commands echo is scrubbed
 * by normalize().
 */
function withOrigin(r: TestRepo): void {
  const remote = r.abs("remote.git");
  const init = spawnSync("git", ["init", "--bare", "-b", "main", remote], { encoding: "utf8" });
  if (init.status !== 0) {
    throw new Error(`bare init failed: ${init.stderr}`);
  }
  r.runGit(["remote", "add", "origin", remote]);
  r.runGit(["push", "-q", "origin", "main"]);
}

export interface GoldenScenario {
  name: string;
  description: string;
  run: () => ScenarioResult;
  /** If set, the runner will skip this scenario with this reason. */
  skip?: string;
}

export const scenarios: GoldenScenario[] = [
  {
    name: "opened-empty",
    description: "sd opened on a clean workspace",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["opened"]) };
    },
  },
  {
    name: "opened-one-edit",
    description: "sd opened after editing a tracked file",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.writeFile("a.txt", "a edited\n");
      return { repo, result: repo.runSd(["opened"]) };
    },
  },
  {
    name: "status-clean",
    description: "sd status on a clean workspace (nested branch/files/conflicts shape)",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["status"]) };
    },
  },
  {
    name: "status-one-edit",
    description: "sd status after editing a tracked file",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.writeFile("a.txt", "a edited\n");
      return { repo, result: repo.runSd(["status"]) };
    },
  },
  {
    name: "print-head",
    description: "sd print outputs file contents at HEAD",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "line1\nline2\n", "first"]] });
      return { repo, result: repo.runSd(["print", "a.txt"]) };
    },
  },
  {
    name: "changes-limit-2",
    description: "sd changes -m 2 on a 3-commit repo",
    run: () => {
      const repo = new TestRepo({
        seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"], ["c.txt", "c\n", "c3"]],
      });
      return { repo, result: repo.runSd(["changes", "-m", "2"]) };
    },
  },
  {
    name: "help-bare",
    description: "sd help with no command",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help"]) };
    },
  },
  {
    name: "help-pack",
    description: "sd help pack",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "pack"]) };
    },
  },
  {
    name: "help-apply",
    description: "sd help apply",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "apply"]) };
    },
  },
  {
    name: "help-undo",
    description: "sd help undo",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "undo"]) };
    },
  },
  {
    name: "help-reopen",
    description: "sd help reopen",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "reopen"]) };
    },
  },
  {
    name: "help-label",
    description: "sd help label",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "label"]) };
    },
  },
  {
    name: "help-labels",
    description: "sd help labels",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "labels"]) };
    },
  },
  {
    name: "help-opened",
    description: "sd help opened",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "opened"]) };
    },
  },
  {
    name: "help-change",
    description: "sd help change",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "change"]) };
    },
  },
  {
    name: "help-submit",
    description: "sd help submit",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["help", "submit"]) };
    },
  },

  // --- Read / list commands --------------------------------------------------
  {
    name: "files-glob",
    description: "sd files src/... lists tracked files under a directory",
    run: () => {
      const repo = new TestRepo({
        seed: [["src/foo.ts", "x\n", "c1"], ["src/bar.ts", "y\n", "c2"], ["README.md", "z\n", "c3"]],
      });
      return { repo, result: repo.runSd(["files", "src/..."]) };
    },
  },
  {
    name: "branch-list",
    description: "sd branch lists branches",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["branch"]) };
    },
  },
  {
    name: "label-create",
    description: "sd label creates a lightweight label (git tag)",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["label", "release-1"]) };
    },
  },
  {
    name: "labels-list",
    description: "sd labels lists labels after one is created",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.runSd(["label", "release-1"]);
      return { repo, result: repo.runSd(["labels"]) };
    },
  },
  {
    name: "stream-list",
    description: "sd stream lists streams with one extra named stream",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.runSd(["stream", "feature-x"]);
      return { repo, result: repo.runSd(["stream"]) };
    },
  },
  {
    name: "log-smartlog",
    description: "sd log smartlog on a single-stream repo",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["log"]) };
    },
  },
  {
    name: "filelog-two-commits",
    description: "sd filelog on a file with two commits",
    run: () => {
      const repo = new TestRepo({
        seed: [["a.txt", "v1\n", "first"], ["a.txt", "v2\n", "second"]],
      });
      return { repo, result: repo.runSd(["filelog", "a.txt"]) };
    },
  },
  {
    name: "describe-head",
    description: "sd describe HEAD with description, file list, and diff",
    run: () => {
      const repo = new TestRepo({
        seed: [["a.txt", "one\ntwo\nthree\n", "first"], ["a.txt", "one\nTWO\nthree\n", "second commit message"]],
      });
      return { repo, result: repo.runSd(["describe", "HEAD"]) };
    },
  },
  {
    name: "materialize-default",
    description: "sd materialize returns base and post-image content for an edited file",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "one\nTWO\n" });
      return { repo, result: repo.runSd(["materialize", "a.txt", "-c", "default"]) };
    },
  },
  {
    name: "chunks-split",
    description: "sd chunks on a file split across changelists",
    run: () => {
      const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "first"]] });
      repo.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      repo.runSd(["change", "fix"]);
      repo.runSd(["chunk", "-c", "fix", "f.txt:2-2"]);
      return { repo, result: repo.runSd(["chunks", "f.txt"]) };
    },
  },
  {
    name: "config-list",
    description: "sd config list after setting a workspace value",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.runSd(["config", "set", "pack.client", "SODA-CLIENT"]);
      return { repo, result: repo.runSd(["config", "list"]) };
    },
  },
  {
    name: "config-get",
    description: "sd config get a single value with its origin",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.runSd(["config", "set", "pack.client", "SODA-CLIENT"]);
      return { repo, result: repo.runSd(["config", "get", "pack.client", "--show-origin"]) };
    },
  },

  // --- Pending / changelist commands -----------------------------------------
  {
    name: "change-create",
    description: "sd change creates a named pending changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["change", "fix-auth"]) };
    },
  },
  {
    name: "reopen-to-cl",
    description: "sd reopen moves an opened file into a named changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.writeFile("a.txt", "a edited\n");
      repo.runSd(["change", "fix-auth"]);
      return { repo, result: repo.runSd(["reopen", "-c", "fix-auth", "a.txt"]) };
    },
  },
  {
    name: "revert-one",
    description: "sd revert discards pending changes for one file",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "a edited\n" });
      return { repo, result: repo.runSd(["revert", "a.txt"]) };
    },
  },
  {
    name: "chunk-assign",
    description: "sd chunk assigns a changed line range to a named changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n", "first"]] });
      repo.writeFile("f.txt", "1\nB\n3\n");
      repo.runSd(["change", "fix"]);
      return { repo, result: repo.runSd(["chunk", "-c", "fix", "f.txt:2-2"]) };
    },
  },
  {
    name: "diff-one",
    description: "sd diff on one edited file",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\nthree\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "one\nTWO\nthree\n" });
      return { repo, result: repo.runSd(["diff", "a.txt"]) };
    },
  },
  {
    name: "shelve-cl",
    description: "sd shelve shelves a named changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      const cl = repo.newCl("to-shelve");
      repo.open("edit", ["a.txt"], { cl, content: "shelved\n" });
      return { repo, result: repo.runSd(["shelve", "-c", cl]) };
    },
  },
  {
    name: "unshelve-cl",
    description: "sd unshelve restores a shelved changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      const cl = repo.newCl("to-shelve");
      repo.open("edit", ["a.txt"], { cl, content: "shelved\n" });
      repo.runSd(["shelve", "-c", cl]);
      repo.runSd(["revert", "a.txt"]);
      repo.runGit(["checkout", "--", "a.txt"]);
      return { repo, result: repo.runSd(["unshelve", "-s", cl]) };
    },
  },

  // --- Write / history commands ----------------------------------------------
  {
    name: "submit-default",
    description: "sd submit commits the default changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "a edited\n" });
      return { repo, result: repo.runSd(["submit", "-d", "edit a"]) };
    },
  },
  {
    name: "undo-submitted",
    description: "sd undo opens the inverse of a submitted change in a new CL",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "v1\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "v2\n" });
      const sub = repo.runSd(["submit", "-d", "second"]);
      const sha = String((JSON.parse(sub.stdout) as { data: Array<{ submittedChange?: string }> }).data[0].submittedChange);
      return { repo, result: repo.runSd(["undo", sha]) };
    },
  },
  {
    name: "pack-cl",
    description: "sd pack writes a portable .dpk for the default changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "a edited\n" });
      return { repo, result: repo.runSd(["pack", "default", "-o", repo.abs("pack.dpk")]) };
    },
  },
  {
    name: "apply-dpk",
    description: "sd apply imports a .dpk into a new pending changelist",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "a edited\n" });
      const dpk = repo.abs("pack.dpk");
      repo.runSd(["pack", "default", "-o", dpk]);
      repo.runSd(["revert", "a.txt"]);
      repo.runGit(["checkout", "--", "a.txt"]);
      return { repo, result: repo.runSd(["apply", dpk]) };
    },
  },
  {
    name: "goto-preview",
    description: "sd goto -n previews a workspace move without touching HEAD",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "target\n" });
      const sub = repo.runSd(["submit", "-d", "target"]);
      const sha = String((JSON.parse(sub.stdout) as { data: Array<{ submittedChange?: string }> }).data[0].submittedChange);
      repo.open("edit", ["a.txt"], { content: "tip\n" });
      repo.runSd(["submit", "-d", "tip"]);
      return { repo, result: repo.runSd(["goto", "-n", sha]) };
    },
  },
  {
    name: "restore-preview",
    description: "sd restore -n previews rewinding a single file",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "base\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "target\n" });
      const sub = repo.runSd(["submit", "-d", "target"]);
      const sha = String((JSON.parse(sub.stdout) as { data: Array<{ submittedChange?: string }> }).data[0].submittedChange);
      repo.open("edit", ["a.txt"], { content: "tip\n" });
      repo.runSd(["submit", "-d", "tip"]);
      return { repo, result: repo.runSd(["restore", `a.txt@${sha}`, "-n"]) };
    },
  },

  // --- Conflict / merge / stream ---------------------------------------------
  {
    name: "conflicts-list",
    description: "sd conflicts lists a carried conflict from a stream pull",
    run: () => {
      const repo = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
      makeConflict(repo);
      return { repo, result: repo.runSd(["conflicts"]) };
    },
  },
  {
    name: "conflicts-chunks",
    description: "sd conflicts --chunks lists one record per conflict chunk",
    run: () => {
      const repo = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
      makeConflict(repo);
      return { repo, result: repo.runSd(["conflicts", "--chunks"]) };
    },
  },
  {
    name: "merge-conflict",
    description: "sd merge records an overlapping stream merge as conflicted",
    run: () => {
      const repo = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
      divergentStreams(repo);
      return { repo, result: repo.runSd(["merge", "feature-a"]) };
    },
  },
  {
    name: "resolve-conflict",
    description: "sd resolve clears a carried conflict after the file is reconciled",
    run: () => {
      const repo = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
      makeConflict(repo);
      repo.writeFile("conf.txt", "RESOLVED\n");
      return { repo, result: repo.runSd(["resolve", "conf.txt"]) };
    },
  },

  // --- Misc ------------------------------------------------------------------
  {
    name: "vdiff-html",
    description: "sd vdiff --html writes an artifact and emits the stdout envelope",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\nthree\n", "first"]] });
      repo.open("edit", ["a.txt"], { content: "one\nTWO\nthree\n" });
      return { repo, result: repo.runSd(["vdiff", "--html", "vdiff.html"]) };
    },
  },
  {
    name: "schema-summary",
    description: "sd schema --summary returns the command catalog summary",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["schema", "--summary"]) };
    },
  },
  {
    name: "schema-doctor",
    description: "sd schema doctor returns the catalog slice for one command",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["schema", "doctor"]) };
    },
  },
  {
    name: "doctor",
    description: "sd doctor verifies the environment",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["doctor"]) };
    },
  },

  // --- Network (deterministic -n previews against a local bare remote) --------
  // The real success output of push/pull/sync narrates remote ref motion that
  // is not reducible to stable tokens even after scrubbing, so the previews are
  // goldened instead. They still exercise the full reconcile planning path.
  {
    name: "push-preview",
    description: "sd push -n previews publishing the current branch",
    run: () => {
      const repo = new TestRepo({ seed: [[".gitignore", "/remote.git\n", "ignore remote"], ["a.txt", "a\n", "first"]] });
      withOrigin(repo);
      repo.open("edit", ["a.txt"], { content: "a edited\n" });
      repo.runSd(["submit", "-d", "local work"]);
      return { repo, result: repo.runSd(["push", "-n"]) };
    },
  },
  {
    name: "pull-preview",
    description: "sd pull -n previews reconciling the current branch inbound",
    run: () => {
      const repo = new TestRepo({ seed: [[".gitignore", "/remote.git\n", "ignore remote"], ["a.txt", "a\n", "first"]] });
      withOrigin(repo);
      return { repo, result: repo.runSd(["pull", "-n"]) };
    },
  },
  {
    name: "sync-preview",
    description: "sd sync -n previews pull + push for the current branch",
    run: () => {
      const repo = new TestRepo({ seed: [[".gitignore", "/remote.git\n", "ignore remote"], ["a.txt", "a\n", "first"]] });
      withOrigin(repo);
      repo.open("edit", ["a.txt"], { content: "a edited\n" });
      repo.runSd(["submit", "-d", "local work"]);
      return { repo, result: repo.runSd(["sync", "-n"]) };
    },
  },

  // --- Intentionally NOT goldened --------------------------------------------
  // `update` is a destructive self-update (git pull + npm install + rebuild of
  // this very checkout); running it in a golden would mutate the dev tree.
  // `vdiff` serve mode starts a long-lived localhost HTTP server with a random
  // port and token, so it has no terminating deterministic stdout. The
  // `vdiff --html` artifact path above covers the vdiff envelope instead.
];
