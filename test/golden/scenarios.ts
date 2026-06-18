// Golden corpus scenario catalog. Each scenario:
//   - has a stable `name` used as the on-disk corpus directory
//   - sets up a fresh TestRepo deterministically
//   - runs a single sd command
//   - returns { repo, result } so the runner can normalize and compare
//
// Add new scenarios by appending here. After adding a new scenario, capture
// its expected output by running:
//   node scripts/update-goldens.mjs <scenario-name>

import { TestRepo, type RunResult } from "../e2e/harness.js";

export interface ScenarioResult {
  repo: TestRepo;
  result: RunResult;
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
    name: "info-basic",
    description: "sd info on a fresh repo with one commit",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
      return { repo, result: repo.runSd(["info"]) };
    },
  },
  {
    name: "info-json",
    description: "sd info --json envelope shape",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
      return { repo, result: repo.runSd(["info", "--json"]) };
    },
  },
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
    description: "sd opened after sd edit",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.runSd(["edit", "a.txt"]);
      return { repo, result: repo.runSd(["opened"]) };
    },
  },
  {
    name: "edit-text-file",
    description: "sd edit reports depot path and edit action",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      return { repo, result: repo.runSd(["edit", "a.txt"]) };
    },
  },
  {
    name: "add-new-file",
    description: "sd add reports depot path and add action",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.writeFile("new.txt", "fresh\n");
      return { repo, result: repo.runSd(["add", "new.txt"]) };
    },
  },
  {
    name: "delete-existing-file",
    description: "sd delete reports depot path and delete action",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"], ["b.txt", "b\n", "second"]] });
      return { repo, result: repo.runSd(["delete", "a.txt"]) };
    },
  },
  {
    name: "where-basic",
    description: "sd where maps local path to repo-relative + absolute paths",
    run: () => {
      const repo = new TestRepo({ seed: [["src/foo.ts", "x\n", "first"]] });
      return { repo, result: repo.runSd(["where", "src/foo.ts"]) };
    },
  },
  {
    name: "have-basic",
    description: "sd have on a repo with one tracked file",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
      return { repo, result: repo.runSd(["have"]) };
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
    name: "pending-one-edit",
    description: "sd pending after sd edit",
    run: () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
      repo.runSd(["edit", "a.txt"]);
      return { repo, result: repo.runSd(["pending"]) };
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
];
