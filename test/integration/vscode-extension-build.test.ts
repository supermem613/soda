// Guards the in-repo VS Code extension (extensions/vscode) so its consumer code
// cannot silently rot when the sd JSON contract changes. The extension is a
// separate package with its own toolchain, so the build test skips cleanly when
// its node_modules are absent (run `npm install` in extensions/vscode to enable
// it locally / in CI). The schemaVersion-pin test always runs and ties the
// extension's hard-coded version check to the CLI's source-of-truth constant.

import { createRequire } from "node:module";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { SCHEMA_VERSION } from "../../src/formatters/index.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const EXT_DIR = path.join(HERE, "..", "..", "extensions", "vscode");
const EXT_SRC = path.join(EXT_DIR, "src", "extension.ts");
const EXT_TSCONFIG = path.join(EXT_DIR, "tsconfig.json");
const LOCAL_TSC = path.join(EXT_DIR, "node_modules", "typescript", "bin", "tsc");
const requireFromExt = createRequire(import.meta.url);

describe("vscode extension stays consumable", () => {
  const toolchainReady = fs.existsSync(LOCAL_TSC);

  it(
    "typechecks against its own tsconfig",
    { skip: toolchainReady ? false : "extensions/vscode toolchain not installed (npm install there to enable)" },
    () => {
      const ts = requireFromExt(path.join(EXT_DIR, "node_modules", "typescript"));
      const configFile = ts.readConfigFile(EXT_TSCONFIG, ts.sys.readFile);
      assert.ifError(configFile.error);
      const parsed = ts.parseJsonConfigFileContent(configFile.config, ts.sys, EXT_DIR, { noEmit: true }, EXT_TSCONFIG);
      const program = ts.createProgram(parsed.fileNames, parsed.options);
      const diagnostics = ts.getPreEmitDiagnostics(program);
      assert.deepEqual(
        diagnostics,
        [],
        `extension tsc failed:\n${ts.formatDiagnosticsWithColorAndContext(diagnostics, {
          getCanonicalFileName: (f: string) => f,
          getCurrentDirectory: () => EXT_DIR,
          getNewLine: () => "\n",
        })}`,
      );
    },
  );

  it("pins its schemaVersion check to the CLI source-of-truth SCHEMA_VERSION", () => {
    // This runs even without the extension toolchain so a SCHEMA_VERSION bump
    // can never leave the extension's `isSchemaSummary` guard stale unnoticed.
    const src = fs.readFileSync(EXT_SRC, "utf8");
    assert.match(
      src,
      new RegExp(`schemaVersion\\s*===\\s*${SCHEMA_VERSION}\\b`),
      `extensions/vscode/src/extension.ts must check schemaVersion === ${SCHEMA_VERSION} (the current SCHEMA_VERSION)`,
    );
  });
});
