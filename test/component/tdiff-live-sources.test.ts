import { test } from "node:test";
import assert from "node:assert/strict";
import { TestRepo } from "./harness.js";

test("sd tdiff renders working tree, commit, stream, and history sources", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "init"]] });
  try {
    await repo.open("edit", ["a.txt"], { content: "one\nTWO\n" });

    for (const { args, history } of [
      { args: ["tdiff"], history: false },
      { args: ["tdiff", "-c", "HEAD"], history: false },
      { args: ["tdiff", "--stream", "."], history: false },
      { args: ["tdiff", "...", "-m", "1"], history: true },
    ]) {
      const result = await repo.runCliHarness(args, { skipJournalContract: true });
      assert.equal(result.status, 0, `${args.join(" ")}: ${result.stderr || result.stdout}`);
      assert.match(result.stdout, /^sd tdiff/m, args.join(" "));
      if (history) {
        assert.match(result.stdout, /^source /m, "history mode must list selectable source ids");
      }
    }
  } finally {
    repo.destroy();
  }
});
