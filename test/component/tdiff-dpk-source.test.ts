import path from "node:path";
import { test } from "node:test";
import assert from "node:assert/strict";
import { TestRepo } from "./harness.js";

test("sd tdiff renders a positional DPK as read-only terminal text", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "one\ntwo\nthree\n", "init"]] });
  try {
    await repo.open("edit", ["a.txt"], { content: "one\nTWO\nthree\n" });
    const packPath = path.join(repo.cwd, "change.dpk");
    const pack = await repo.runSd(["pack", "default", "-o", packPath]);
    assert.equal(pack.status, 0, pack.stderr || pack.stdout);

    const view = await repo.runCliHarness(["tdiff", packPath], { skipJournalContract: true });
    assert.equal(view.status, 0, view.stderr || view.stdout);
    assert.match(view.stdout, /^sd tdiff/m);
    assert.match(view.stdout, /a\.txt/);
    assert.match(view.stdout, /\+TWO/);
    assert.equal(view.stdout.includes("http://"), false);
  } finally {
    repo.destroy();
  }
});
