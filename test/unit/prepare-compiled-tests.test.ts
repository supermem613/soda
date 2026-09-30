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
      fs.mkdirSync(path.join(fixture, "rust", "target", "debug"), { recursive: true });
      fs.mkdirSync(path.join(fixture, ".sd", "journal"), { recursive: true });
      fs.writeFileSync(path.join(fixture, "src", "sample.ts"), "export const value: number = 1;\n");
      fs.writeFileSync(path.join(fixture, "test", "run.mjs"), "export {};\n");
      fs.writeFileSync(path.join(fixture, "dist", "cli.js"), "export {};\n");
      fs.writeFileSync(path.join(fixture, "rust", "target", "debug", "sd.exe"), "generated\n");
      fs.writeFileSync(path.join(fixture, ".sd", "journal", "state.json"), "{}\n");

      const { prepareCompiledTests } = await import(pathToFileURL(path.resolve("scripts", "prepare-compiled-tests.mjs")).href);
      const output = await prepareCompiledTests(fixture, { log: () => undefined });
      assert.equal(output.ok, true);
      assert.equal(output.skipped.includes(".sd"), true);
      assert.equal(output.skipped.includes("rust/target"), true);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "src", "sample.js")), true);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "test", "run.mjs")), true);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "dist", "cli.js")), true);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "rust", "target")), false);
    } finally {
      fs.rmSync(fixture, { recursive: true, force: true });
    }
  });

  it("reuses up-to-date outputs and prunes removed sources on a second run", async () => {
    const fixture = fs.mkdtempSync(path.join(os.tmpdir(), "soda-prepare-incremental-"));
    try {
      fs.mkdirSync(path.join(fixture, "src"), { recursive: true });
      fs.mkdirSync(path.join(fixture, "test"), { recursive: true });
      fs.writeFileSync(path.join(fixture, "src", "keep.ts"), "export const value: number = 1;\n");
      fs.writeFileSync(path.join(fixture, "src", "drop.ts"), "export const gone: number = 2;\n");
      fs.writeFileSync(path.join(fixture, "test", "run.mjs"), "export {};\n");

      const { prepareCompiledTests } = await import(pathToFileURL(path.resolve("scripts", "prepare-compiled-tests.mjs")).href);
      await prepareCompiledTests(fixture, { log: () => undefined });

      const keepJs = path.join(fixture, "test-results", "compiled", "src", "keep.js");
      const dropJs = path.join(fixture, "test-results", "compiled", "src", "drop.js");
      assert.equal(fs.existsSync(keepJs), true);
      assert.equal(fs.existsSync(dropJs), true);

      const sentinel = `${fs.readFileSync(keepJs, "utf8")}// sentinel preserved\n`;
      fs.writeFileSync(keepJs, sentinel, "utf8");
      fs.rmSync(path.join(fixture, "src", "drop.ts"));
      fs.writeFileSync(path.join(fixture, "src", "added.ts"), "export const added: number = 3;\n");

      const second = await prepareCompiledTests(fixture, { log: () => undefined });
      assert.equal(second.ok, true);
      assert.equal(fs.readFileSync(keepJs, "utf8"), sentinel);
      assert.equal(fs.existsSync(path.join(fixture, "test-results", "compiled", "src", "added.js")), true);
      assert.equal(fs.existsSync(dropJs), false);
    } finally {
      fs.rmSync(fixture, { recursive: true, force: true });
    }
  });

  it("recompiles when source content changes even if its mtime is older than the compiled output", async () => {
    const fixture = fs.mkdtempSync(path.join(os.tmpdir(), "soda-prepare-backdated-"));
    try {
      fs.mkdirSync(path.join(fixture, "src"), { recursive: true });
      fs.mkdirSync(path.join(fixture, "test"), { recursive: true });
      const srcFile = path.join(fixture, "src", "sample.ts");
      fs.writeFileSync(srcFile, "export const value: number = 1;\n");
      fs.writeFileSync(path.join(fixture, "test", "run.mjs"), "export {};\n");

      const { prepareCompiledTests } = await import(pathToFileURL(path.resolve("scripts", "prepare-compiled-tests.mjs")).href);
      await prepareCompiledTests(fixture, { log: () => undefined });

      const jsPath = path.join(fixture, "test-results", "compiled", "src", "sample.js");
      assert.match(fs.readFileSync(jsPath, "utf8"), /value = 1;/);
      const compiledMtimeMs = fs.statSync(jsPath).mtimeMs;

      // Materialization workflows (soda sidequests) restore working files with
      // backdated timestamps, so a genuinely newer edit can carry an mtime older
      // than the previously compiled output. Invalidation must follow content,
      // not mtime, or the suite silently runs stale compiled tests.
      fs.writeFileSync(srcFile, "export const value: number = 999;\n");
      const older = new Date(compiledMtimeMs - 60_000);
      fs.utimesSync(srcFile, older, older);

      await prepareCompiledTests(fixture, { log: () => undefined });

      const recompiled = fs.readFileSync(jsPath, "utf8");
      assert.match(recompiled, /value = 999;/, "expected recompiled output to reflect the new source content");
      assert.doesNotMatch(recompiled, /value = 1;/);
    } finally {
      fs.rmSync(fixture, { recursive: true, force: true });
    }
  });
});
