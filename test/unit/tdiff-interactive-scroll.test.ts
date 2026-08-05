import { test } from "node:test";
import assert from "node:assert/strict";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import { runInteractiveTdiff } from "../../src/tdiff/interactive.js";
import type { ReviewFrame } from "../../src/tdiff/frame.js";
import type { InteractiveTerminalDriver, TdiffTerminalCommand } from "../../src/tdiff/terminal.js";

test("interactive tdiff applies page scrolling to the selected diff pane", async () => {
  const diff = [
    "@@ -1,30 +1,30 @@",
    ...Array.from({ length: 30 }, (_, index) => ` line ${index + 1}`),
  ].join("\n");
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [{ kind: "file", path: "long.ts", diff }],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const commands: TdiffTerminalCommand[] = ["focusNext", "pageDown", "exit"];
  const frames: ReviewFrame[] = [];
  const driver: InteractiveTerminalDriver = {
    enter() {},
    exit() {},
    width: () => 100,
    height: () => 10,
    draw: (frame) => frames.push(frame),
    nextCommand: async () => commands.shift() ?? "exit",
    mousePosition: () => undefined,
    prompt: async () => "",
    confirm: async () => false,
  };

  await runInteractiveTdiff(new ReviewController(providers), driver);

  assert.ok(frames.some((frame) => frame.scrollOffset > 0));
  assert.ok(frames.some((frame) => frame.lines.join("\n").includes("line 8")));
});

test("interactive tdiff scrolls one quarter viewport per mouse-wheel tick", async () => {
  const height = 22;
  const diff = [
    "@@ -1,60 +1,60 @@",
    ...Array.from({ length: 60 }, (_, index) => ` line ${index + 1}`),
  ].join("\n");
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [{ kind: "file", path: "long.ts", diff }],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const commands: TdiffTerminalCommand[] = ["focusNext", "scrollDown", "exit"];
  const frames: ReviewFrame[] = [];
  const driver: InteractiveTerminalDriver = {
    enter() {},
    exit() {},
    width: () => 100,
    height: () => height,
    draw: (frame) => frames.push(frame),
    nextCommand: async () => commands.shift() ?? "exit",
    mousePosition: () => ({ x: 50, y: 5 }),
    prompt: async () => "",
    confirm: async () => false,
  };

  await runInteractiveTdiff(new ReviewController(providers), driver);

  const visibleViewport = height - 6;
  assert.equal(Math.max(...frames.map((frame) => frame.scrollOffset)), Math.floor(visibleViewport / 4));
});
