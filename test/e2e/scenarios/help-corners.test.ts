import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();
const ESC = String.fromCharCode(27);

async function withStderrTty<T>(isTTY: boolean, run: () => Promise<T>): Promise<T> {
  const descriptor = Object.getOwnPropertyDescriptor(process.stderr, "isTTY");
  Object.defineProperty(process.stderr, "isTTY", { configurable: true, value: isTTY });
  try {
    return await run();
  } finally {
    if (descriptor) {
      Object.defineProperty(process.stderr, "isTTY", descriptor);
    } else {
      Reflect.deleteProperty(process.stderr, "isTTY");
    }
  }
}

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

  it("captures help without terminal color even when process stderr is a TTY", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await withStderrTty(true, () => r.runSd(["help"]));
      assert.equal(out.status, 0, out.stderr || out.stdout);
      assert.equal(out.stdout, "");
      assert.match(out.stderr, /Usage:/);
      assert.equal(out.stderr.includes(`${ESC}[`), false, "captured help should be stable for golden tests");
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
