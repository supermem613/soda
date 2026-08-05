import { test } from "node:test";
import assert from "node:assert/strict";
import { withTerminalSession, type TerminalSessionDriver } from "../../src/tdiff/terminal.js";

test("terminal sessions restore state after success and exceptions", async () => {
  const events: string[] = [];
  const driver: TerminalSessionDriver = {
    enter() {
      events.push("enter");
    },
    exit() {
      events.push("exit");
    },
  };

  await withTerminalSession(driver, async () => {
    events.push("work");
  });
  await assert.rejects(
    withTerminalSession(driver, async () => {
      events.push("throw");
      throw new Error("boom");
    }),
    /boom/,
  );

  assert.deepEqual(events, ["enter", "work", "exit", "enter", "throw", "exit"]);
});
