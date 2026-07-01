import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("help", () => {
  it("resolves a known topic and exposes the command-specific help contract", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["help", "update"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      assert.equal(out.stdout, "");
      assert.match(out.stderr, /Usage:/);
      assert.match(out.stderr, /Self-update: git pull, npm install, and rebuild sd/);
      assert.match(out.stderr, /update/);
    } finally {
      r.destroy();
    }
  });

  it("reports unknown help topics as operational errors", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["help", "florpwidget"]);
      assert.notEqual(out.status, 0);
      assert.match(out.stderr + out.stdout, /unknown topic|florpwidget/i);
    } finally {
      r.destroy();
    }
  });
});
