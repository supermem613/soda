import { test } from "node:test";
import assert from "node:assert/strict";
import terminalKit from "terminal-kit";
import { createTerminalKitDriver } from "../../src/tdiff/terminal.js";
import { isRuntimeFunction } from "../../src/domain/runtime-type.js";

test("terminal-kit driver leaves fullscreen when input setup fails", () => {
  const events: string[] = [];
  const terminal = new Proxy(terminalKit.terminal, {
    get(target, prop) {
      if (prop === "fullscreen") {
        return (enabled: boolean) => {
          events.push(`fullscreen ${enabled}`);
        };
      }
      if (prop === "grabInput") {
        return () => {
          events.push("grab");
          throw new Error("input failed");
        };
      }
      const value = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
      return isRuntimeFunction(value) ? Function.prototype.bind.call(value, target) : value;
    },
  });
  const driver = createTerminalKitDriver(terminal);

  assert.throws(() => driver.enter(), /input failed/);
  assert.deepEqual(events, ["fullscreen true", "grab", "fullscreen false"]);
});

test("terminal-kit driver applies mouse coordinates only to mouse commands", async () => {
  const listeners = new Map<string, (...args: unknown[]) => void>();
  const terminal = new Proxy(terminalKit.terminal, {
    get(target, prop) {
      if (prop === "width") {
        return 120;
      }
      if (prop === "height") {
        return 30;
      }
      if (prop === "on") {
        return (name: string, listener: (...args: unknown[]) => void) => {
          listeners.set(name, listener);
        };
      }
      if (prop === "off") {
        return (name: string) => {
          listeners.delete(name);
        };
      }
      const value = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
      return isRuntimeFunction(value) ? Function.prototype.bind.call(value, target) : value;
    },
  });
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
