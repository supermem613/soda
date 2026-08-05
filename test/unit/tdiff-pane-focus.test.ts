import { test } from "node:test";
import assert from "node:assert/strict";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import { hitTestReviewFrame, renderReviewFrame } from "../../src/tdiff/frame.js";
import { runInteractiveTdiff } from "../../src/tdiff/interactive.js";
import { terminalCommand, type InteractiveTerminalDriver, type TdiffTerminalCommand } from "../../src/tdiff/terminal.js";

test("tdiff exposes pane focus and mouse hit targets", () => {
  const frame = renderReviewFrame([
    { kind: "file", path: "a.ts", action: "edit", diff: "@@ -1 +1 @@\n-old\n+new" },
    { kind: "file", path: "b.ts", action: "add" },
  ], { width: 120, height: 12, selectedFileIndex: 0, focus: "original" });

  assert.ok(frame.rows.some((row) => row.some((segment) => segment.style === "column-header-focused")));
  assert.deepEqual(hitTestReviewFrame(frame, 5, 4), { kind: "file", index: 0 });
  assert.deepEqual(hitTestReviewFrame(frame, 35, 4), { kind: "pane", pane: "original" });
  assert.deepEqual(hitTestReviewFrame(frame, 90, 4), { kind: "pane", pane: "modified" });
  assert.equal(terminalCommand("TAB"), "focusNext");
  assert.equal(terminalCommand("SHIFT_TAB"), "focusPrevious");
});

test("tdiff mouse clicks select files from the sidebar", async () => {
  const providers: VdiffProviders = {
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
  const commands: TdiffTerminalCommand[] = ["mouseClick", "exit"];
  const controller = new ReviewController(providers);
  const driver: InteractiveTerminalDriver = {
    enter() {},
    exit() {},
    width: () => 120,
    height: () => 12,
    draw() {},
    nextCommand: async () => commands.shift() ?? "exit",
    mousePosition: () => ({ x: 5, y: 5 }),
    prompt: async () => "",
    confirm: async () => false,
  };

  await runInteractiveTdiff(controller, driver);

  assert.equal(controller.snapshot().selectedFileIndex, 1);
});

test("tdiff draws one immediate frame for a file click without a detail provider", async () => {
  const providers: VdiffProviders = {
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
  let commandIndex = 0;
  let frames = 0;
  let framesBeforeClick = 0;
  let framesAfterClick = 0;
  const driver: InteractiveTerminalDriver = {
    enter() {},
    exit() {},
    width: () => 120,
    height: () => 12,
    draw: () => {
      frames += 1;
    },
    nextCommand: async () => {
      if (commandIndex === 0) {
        commandIndex += 1;
        framesBeforeClick = frames;
        return "mouseClick";
      }
      framesAfterClick = frames;
      return "exit";
    },
    mousePosition: () => ({ x: 5, y: 5 }),
    prompt: async () => "",
    confirm: async () => false,
  };

  await runInteractiveTdiff(new ReviewController(providers), driver);

  assert.equal(framesAfterClick - framesBeforeClick, 1);
});
