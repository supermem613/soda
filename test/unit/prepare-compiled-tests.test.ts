import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

describe("prepare compiled tests", () => {
  it("skips repo-local soda state while compiling normal files", async () => {
    const fixture = fs.mkdtempSync(path.join(os.tmpdir(), "soda-prepare-compiled-"));
    try {
      fs.mkdirSync(path.join(fixture, "src"), { recursive: true });
      fs.mkdirSync(path.join(fixture, "test"), { recursive: true });
      fs.mkdirSync(path.join(fixture, "dist"), { recursive: true });
      fs.mkdirSync(path.join(fixture, ".sd", "journal"), { recursive: true });
      fs.writeFileSync(path.join(fixture, "src", "sample.ts"), "export const value: number = 1;\n");
      fs.writeFileSync(path.join(fixture, "test", "run.mjs"), "export {};\n");
      fs.writeFileSync(path.join(fixture, "dist", "cli.js"), "export {};\n");
      fs.writeFileSync(path.join(fixture, ".sd", "journal", "state.json"), "{}\n");

      const { prepareCompiledTests } = await import(pathToFileURL(path.resolve("scripts", "prepare-compiled-tests.mjs")).href);
      const output = prepareCompiledTests(fixture, { log: () => undefined });
      assert.equal(output.ok, true);
      assert.equal(output.skipped.includes(".sd"), true);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "src", "sample.js")), true);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "test", "run.mjs")), true);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "dist", "cli.js")), true);
    } finally {
      fs.rmSync(fixture, { recursive: true, force: true });
    }
  });
});
