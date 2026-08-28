import { EventEmitter } from "node:events";
import { test } from "node:test";
import assert from "node:assert/strict";
import { SodaError } from "../../src/errors.js";
import { withTerminalSession, type TerminalSessionDriver } from "../../src/tdiff/terminal.js";

test("terminal sessions restore state when the process receives a termination signal", async () => {
  const signals = new EventEmitter();
  const events: string[] = [];
  const driver: TerminalSessionDriver = {
    enter() {
      events.push("enter");
    },
    exit() {
      events.push("exit");
    },
  };

  const session = withTerminalSession(
    driver,
    () => new Promise<void>(() => {}),
    signals,
  );
  signals.emit("SIGTERM");

  await assert.rejects(session, <TUnparsed>(error: TUnparsed) =>
    error instanceof SodaError && error.exitCode === 143 && /SIGTERM/.test(error.message)
  );
  assert.deepEqual(events, ["enter", "exit"]);
});
