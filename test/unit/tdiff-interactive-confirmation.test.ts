import { test } from "node:test";
import assert from "node:assert/strict";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import { runInteractiveTdiff } from "../../src/tdiff/interactive.js";
import type { InteractiveTerminalDriver, TdiffTerminalCommand } from "../../src/tdiff/terminal.js";

test("tdiff collects the mutation payload before confirmation", async () => {
  const events: string[] = [];
  const commands: TdiffTerminalCommand[] = ["resolveTakeRef", "exit"];
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [{ kind: "merge", path: "a.txt" }],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers, async (action) => {
    events.push(`dispatch ${JSON.stringify(action)}`);
    return [{ kind: "merge", path: "a.txt" }];
  });
  const driver: InteractiveTerminalDriver = {
    enter() {},
    exit() {},
    width: () => 80,
    height: () => 20,
    draw() {},
    nextCommand: async () => commands.shift() ?? "exit",
    mousePosition: () => undefined,
    prompt: async () => {
      events.push("prompt");
      return "other";
    },
    confirm: async (label) => {
      events.push(`confirm ${label}`);
      return true;
    },
  };

  await runInteractiveTdiff(controller, driver);

  assert.equal(events[0], "prompt");
  assert.match(events[1], /^confirm .*"ref":"other"/);
  assert.match(events[2], /^dispatch .*"ref":"other"/);
});
