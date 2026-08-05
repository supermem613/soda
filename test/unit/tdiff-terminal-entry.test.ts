import { test } from "node:test";
import assert from "node:assert/strict";
import type terminalKit from "terminal-kit";
import { createTerminalKitDriver } from "../../src/tdiff/terminal.js";

test("terminal-kit driver leaves fullscreen when input setup fails", () => {
  const events: string[] = [];
  const terminal = {
    fullscreen(enabled: boolean) {
      events.push(`fullscreen ${enabled}`);
    },
    grabInput() {
      events.push("grab");
      throw new Error("input failed");
    },
  } as unknown as typeof terminalKit.terminal;
  const driver = createTerminalKitDriver(terminal);

  assert.throws(() => driver.enter(), /input failed/);
  assert.deepEqual(events, ["fullscreen true", "grab", "fullscreen false"]);
});
