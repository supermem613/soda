import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import { listReviewTasks, postReviewTask } from "../../src/review/taskJournal.js";
import { runInteractiveTdiff } from "../../src/tdiff/interactive.js";
import type { ReviewFrame } from "../../src/tdiff/frame.js";
import type { InteractiveTerminalDriver, TdiffTerminalCommand } from "../../src/tdiff/terminal.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { removeTempDir } from "../support/temp.js";

function makeInitializedRepo(): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-tdiff-thread-"));
  fs.mkdirSync(path.join(root, ".git"), { recursive: true });
  const workspaceDir = path.join(root, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  fs.writeFileSync(path.join(workspaceDir, "meta.json"), `${JSON.stringify({ version: 1 })}\n`);
  fs.writeFileSync(path.join(workspaceDir, "repo-id"), "repo-tdiff-thread\n");
  return root;
}

function fileProviders(): VdiffProviders {
  return {
    getBundle: () => [],
    getManifest: () => [{
      kind: "file",
      path: "a.txt",
      action: "edit",
      diff: "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n",
    }],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
}

test("interactive tdiff overlay compose writes a journal thread", async () => {
  const repoRoot = makeInitializedRepo();
  try {
    const commands: TdiffTerminalCommand[] = ["threadOverlay", "threadCompose", "exit"];
    const frames: ReviewFrame[] = [];
    const liveTasks: Array<{ body?: string; anchor?: { file?: string } }> = [];
    const sessionId = `tdiff-${process.pid}`;
    const driver: InteractiveTerminalDriver = {
      enter() {},
      exit() {},
      width: () => 160,
      height: () => 24,
      draw: (frame) => {
        frames.push(frame);
        try {
          liveTasks.splice(0, liveTasks.length, ...listReviewTasks({
            workspaceDir: repoWorkspaceDir(repoRoot),
            sessionId,
          }));
        } catch {
          liveTasks.splice(0, liveTasks.length);
        }
      },
      nextCommand: async () => commands.shift() ?? "exit",
      mousePosition: () => undefined,
      prompt: async () => "fix this",
      confirm: async () => false,
    };

    await runInteractiveTdiff(new ReviewController(fileProviders()), driver, {
      repoRoot,
      cwd: repoRoot,
    });

    assert.equal(liveTasks.length, 1);
    assert.equal(liveTasks[0]?.body, "fix this");
    assert.equal(liveTasks[0]?.anchor?.file, "a.txt");
    assert.ok(frames.some((frame) => frame.lines.join("\n").includes("THREADS a.txt")));
  } finally {
    removeTempDir(repoRoot);
  }
});

test("interactive tdiff overlay reply and resolve use the journal", async () => {
  const repoRoot = makeInitializedRepo();
  try {
    const commands: TdiffTerminalCommand[] = [
      "threadOverlay",
      "threadCompose",
      "threadReply",
      "threadResolve",
      "exit",
    ];
    const prompts = ["open thread", "agent-facing reply", ""];
    const liveTasks: Array<{ status?: string; messages?: Array<{ body?: string }> }> = [];
    const sessionId = `tdiff-${process.pid}`;
    const driver: InteractiveTerminalDriver = {
      enter() {},
      exit() {},
      width: () => 160,
      height: () => 24,
      draw: () => {
        try {
          liveTasks.splice(0, liveTasks.length, ...listReviewTasks({
            workspaceDir: repoWorkspaceDir(repoRoot),
            sessionId,
          }));
        } catch {
          liveTasks.splice(0, liveTasks.length);
        }
      },
      nextCommand: async () => commands.shift() ?? "exit",
      mousePosition: () => undefined,
      prompt: async () => prompts.shift() ?? "",
      confirm: async () => false,
    };

    await runInteractiveTdiff(new ReviewController(fileProviders()), driver, {
      repoRoot,
      cwd: repoRoot,
    });

    assert.equal(liveTasks.length, 1);
    assert.equal(liveTasks[0]?.status, "resolved");
    assert.equal(liveTasks[0]?.messages?.some((message) => message.body === "agent-facing reply"), true);
  } finally {
    removeTempDir(repoRoot);
  }
});

test("interactive tdiff overlay abandon uses the journal", async () => {
  const repoRoot = makeInitializedRepo();
  try {
    const commands: TdiffTerminalCommand[] = ["threadCompose", "threadAbandon", "exit"];
    const prompts = ["drop this", "not useful"];
    const liveTasks: Array<{ status?: string }> = [];
    const sessionId = `tdiff-${process.pid}`;
    const driver: InteractiveTerminalDriver = {
      enter() {},
      exit() {},
      width: () => 160,
      height: () => 24,
      draw: () => {
        try {
          liveTasks.splice(0, liveTasks.length, ...listReviewTasks({
            workspaceDir: repoWorkspaceDir(repoRoot),
            sessionId,
          }));
        } catch {
          liveTasks.splice(0, liveTasks.length);
        }
      },
      nextCommand: async () => commands.shift() ?? "exit",
      mousePosition: () => undefined,
      prompt: async () => prompts.shift() ?? "",
      confirm: async () => false,
    };

    await runInteractiveTdiff(new ReviewController(fileProviders()), driver, {
      repoRoot,
      cwd: repoRoot,
    });

    assert.equal(liveTasks.length, 1);
    assert.equal(liveTasks[0]?.status, "abandoned");
  } finally {
    removeTempDir(repoRoot);
  }
});

test("interactive tdiff reload refreshes overlay threads from the journal", async () => {
  const repoRoot = makeInitializedRepo();
  try {
    const sessionId = `tdiff-${process.pid}`;
    const snapshots: string[] = [];
    let posted = false;
    const driver: InteractiveTerminalDriver = {
      enter() {},
      exit() {},
      width: () => 160,
      height: () => 24,
      mousePosition: () => undefined,
      prompt: async () => "",
      confirm: async () => false,
      async nextCommand() {
        if (!posted) {
          postReviewTask({
            workspaceDir: repoWorkspaceDir(repoRoot),
            sessionId,
            actor: "human",
            body: "outside thread",
            anchor: { file: "a.txt", line: 2 },
          });
          posted = true;
          return "reload";
        }
        return "exit";
      },
      draw(frame) {
        snapshots.push(frame.lines.join("\n"));
      },
    };
    await runInteractiveTdiff(new ReviewController(fileProviders()), driver, {
      repoRoot,
      cwd: repoRoot,
    });
    assert.ok(snapshots.length >= 2);
    assert.doesNotMatch(snapshots[0] ?? "", /\*\s*2\s+TWO/);
    assert.match(snapshots[snapshots.length - 1] ?? "", /\*\s*2\s+TWO/);
  } finally {
    removeTempDir(repoRoot);
  }
});
