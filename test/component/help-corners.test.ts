import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";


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
  it("resolves a known topic and exposes the command-specific help contract", async () => {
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

  it("captures help without terminal color even when process stderr is a TTY", async () => {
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

  it("uses restrained color only for headings and command names when stderr is a TTY", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await withStderrTty(true, () => r.runSd(["help", "update"]));
      assert.equal(out.status, 0, out.stderr || out.stdout);
      assert.equal(out.stdout, "");
      assert.match(out.stderr, /Usage:/);
      assert.ok(out.stderr.includes(`${ESC}[1m${ESC}[36mUsage:${ESC}[0m`));
      assert.ok(out.stderr.includes(`${ESC}[1m${ESC}[33mupdate${ESC}[0m`));
      assert.equal(out.stderr.includes(`${ESC}[33m    Self-update: git pull, npm install, and rebuild sd`), false);
      assert.equal(out.stderr.includes(`${ESC}[36m    Self-update: git pull, npm install, and rebuild sd`), false);
    } finally {
      r.destroy();
    }
  });

  it("reports unknown help topics as operational errors", async () => {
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
