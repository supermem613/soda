import { test } from "node:test";
import assert from "node:assert/strict";
import type terminalKit from "terminal-kit";
import { createTerminalKitDriver } from "../../src/tdiff/terminal.js";

test("terminal-kit driver leaves fullscreen when input setup fails", () => {
  const events: string[] = [];
  const terminal = /* SAFETY: asserted as typeof terminalKit.terminal. */ {
    fullscreen(enabled: boolean) {
      events.push(`fullscreen ${enabled}`);
    },
    grabInput() {
      events.push("grab");
      throw new Error("input failed");
    },
  } as typeof terminalKit.terminal;
  const driver = createTerminalKitDriver(terminal);

  assert.throws(() => driver.enter(), /input failed/);
  assert.deepEqual(events, ["fullscreen true", "grab", "fullscreen false"]);
});

test("terminal-kit driver applies mouse coordinates only to mouse commands", async () => {
  const listeners = new Map<string, (...args: unknown[]) => void>();
  const terminal = /* SAFETY: asserted as typeof terminalKit.terminal. */ {
    width: 120,
    height: 30,
    on(name: string, listener: (...args: unknown[]) => void) {
      listeners.set(name, listener);
    },
    off(name: string) {
      listeners.delete(name);
    },
  } as typeof terminalKit.terminal;
  const driver = createTerminalKitDriver(terminal);

  const wheelCommand = driver.nextCommand();
  listeners.get("mouse")?.("MOUSE_WHEEL_DOWN", { x: 5, y: 8 });
  assert.equal(await wheelCommand, "scrollDown");
  assert.deepEqual(driver.mousePosition(), { x: 5, y: 8 });

  const keyCommand = driver.nextCommand();
  listeners.get("key")?.("DOWN");
  assert.equal(await keyCommand, "scrollDown");
  assert.equal(driver.mousePosition(), undefined);
});
