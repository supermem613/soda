// Guards the in-repo VS Code extension (extensions/vscode) so its consumer code
// cannot silently rot when the sd JSON contract changes. The schemaVersion-pin
// test always runs and ties the extension's hard-coded version check to the CLI's
// source-of-truth constant.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { SCHEMA_VERSION } from "../../src/formatters/index.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const EXT_DIR = path.join(HERE, "..", "..", "extensions", "vscode");
const EXT_SRC = path.join(EXT_DIR, "src", "extension.ts");

describe("vscode extension stays consumable", () => {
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
