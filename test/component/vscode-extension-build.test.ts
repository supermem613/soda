// Guards the in-repo VS Code extension (extensions/vscode) so its consumer code
// cannot silently rot when the sd JSON contract changes. The schemaVersion-pin
// test always runs and ties the extension's hard-coded version check to the CLI's
// source-of-truth constant.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { SCHEMA_VERSION } from "../../src/formatters/index.js";
import { realRunCheck } from "../../src/platform/proc.js";

function sourceRoot(cwd: string): string {
  const normalized = path.normalize(cwd);
  if (path.basename(normalized) === "compiled" && path.basename(path.dirname(normalized)) === "test-results") {
    return path.dirname(path.dirname(normalized));
  }
  return normalized;
}

const ROOT_DIR = sourceRoot(process.cwd());
const EXT_DIR = path.join(ROOT_DIR, "extensions", "vscode");
const EXT_SRC = path.join(EXT_DIR, "src", "extension.ts");
const GENERATED_CORE = path.join(EXT_DIR, "src", "generated", "sodaCore.ts");

describe("vscode extension stays consumable", () => {
  it("pins its schemaVersion check to the CLI source-of-truth SCHEMA_VERSION", () => {
    // This runs even without the extension toolchain so a SCHEMA_VERSION bump
    // can never leave the generated core's schema guard stale unnoticed.
    const src = fs.readFileSync(GENERATED_CORE, "utf8");
    assert.match(
      src,
      new RegExp(`const SCHEMA_VERSION = ${SCHEMA_VERSION};[\\s\\S]*schemaVersion\\s*===\\s*SCHEMA_VERSION`),
      `extensions/vscode/src/generated/sodaCore.ts must pin schemaVersion to ${SCHEMA_VERSION} (the current SCHEMA_VERSION)`,
    );
  });

  it("typechecks the extension without launching VS Code", () => {
    const freshness = realRunCheck(process.execPath, ["scripts/sync-vscode-core.mjs", "--check"], ROOT_DIR);
    assert.equal(
      freshness.status,
      0,
      [
        "extensions/vscode/src/generated/sodaCore.ts must be current before typechecking.",
        freshness.stdout,
        freshness.stderr,
      ].join("\n"),
    );

    const command = process.platform === "win32" ? "cmd.exe" : "npm";
    const args = process.platform === "win32"
      ? ["/d", "/s", "/c", "npm --no-update-notifier exec -- tsc -p ./"]
      : ["--no-update-notifier", "exec", "--", "tsc", "-p", "./"];
    const result = realRunCheck(command, args, EXT_DIR);

    assert.equal(
      result.status,
      0,
      [
        "extensions/vscode must compile under its package toolchain.",
        result.stdout,
        result.stderr,
      ].join("\n"),
    );
  });

  it("extension binding imports the generated soda core adapter", () => {
    const src = fs.readFileSync(EXT_SRC, "utf8");
    assert.match(src, /from\s+["']\.\/generated\/sodaCore\.js["']/);

    const result = realRunCheck(process.execPath, ["scripts/sync-vscode-core.mjs", "--check"], ROOT_DIR);
    assert.equal(
      result.status,
      0,
      [
        "extensions/vscode/src/generated/sodaCore.ts must be current.",
        result.stdout,
        result.stderr,
      ].join("\n"),
    );
  });

  it("logs the installed extension version during activation", () => {
    const src = fs.readFileSync(EXT_SRC, "utf8");
    assert.match(src, /context\.extension\.packageJSON/);
    assert.match(src, /soda extension \$\{extensionVersion\(context\)\} activated/);
  });
});
