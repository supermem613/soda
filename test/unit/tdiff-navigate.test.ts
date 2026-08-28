import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { ReviewController } from "../../src/review/controller.js";
import {
  readReviewNavigateCommand,
  requestReviewNavigate,
} from "../../src/review/navigate.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import { runInteractiveTdiff } from "../../src/tdiff/interactive.js";
import type { InteractiveTerminalDriver, TdiffTerminalCommand } from "../../src/tdiff/terminal.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { removeTempDir } from "../support/temp.js";

function makeInitializedRepo(): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-tdiff-nav-"));
  fs.mkdirSync(path.join(root, ".git"), { recursive: true });
  const workspaceDir = path.join(root, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  fs.writeFileSync(path.join(workspaceDir, "meta.json"), `${JSON.stringify({ version: 1 })}\n`);
  fs.writeFileSync(path.join(workspaceDir, "repo-id"), "repo-tdiff-nav\n");
  return root;
}

function twoFileProviders(): VdiffProviders {
  return {
    getBundle: () => [],
    getManifest: () => [
      { kind: "file", path: "a.ts", action: "edit", diff: "@@ -1 +1 @@\n-old\n+new" },
      { kind: "file", path: "b.ts", action: "add", diff: "@@ -0,0 +1 @@\n+new" },
    ],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
}

test("interactive tdiff accepts and applies agent navigate", async () => {
  const repoRoot = makeInitializedRepo();
  try {
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const sessionId = `tdiff-${process.pid}`;
    const controller = new ReviewController(twoFileProviders());
    let navigateStatus: string | undefined;
    let appliedStatus: string | undefined;
    let commandsIssued = 0;
    const driver: InteractiveTerminalDriver = {
      enter() {},
      exit() {},
      width: () => 120,
      height: () => 12,
      draw() {
        const command = readReviewNavigateCommand(workspaceDir, sessionId);
        if (command?.status === "applied") {
          appliedStatus = command.status;
        }
      },
      nextCommand: async () => {
        if (commandsIssued === 0) {
          commandsIssued += 1;
          const result = await requestReviewNavigate({
            workspaceDir,
            sessionId,
            file: "b.ts",
            line: 1,
            isProcessAlive: () => true,
          });
          navigateStatus = result.status;
          // SAFETY: liveTick is a valid TdiffTerminalCommand emitted by the driver.
          return "liveTick" as TdiffTerminalCommand;
        }
        return "exit";
      },
      mousePosition: () => undefined,
      prompt: async () => "",
      confirm: async () => false,
    };

    await runInteractiveTdiff(controller, driver, {
      repoRoot,
      cwd: repoRoot,
    });

    assert.equal(navigateStatus, "accepted");
    assert.equal(controller.selectedFile()?.path, "b.ts");
    assert.equal(appliedStatus, "applied");
  } finally {
    removeTempDir(repoRoot);
  }
});
