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
import { buildSchema } from "../../src/registry.js";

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

    // Incremental + shared tsbuildinfo (warmed by prepare-tests) keeps the
    // exclusive wall near a no-op when sources are unchanged.
    const tscEntrypoint = path.join(ROOT_DIR, "node_modules", "typescript", "bin", "tsc");
    const tsBuildInfo = path.join(ROOT_DIR, "test-results", "vscode-extension.tsbuildinfo");
    fs.mkdirSync(path.dirname(tsBuildInfo), { recursive: true });
    const result = realRunCheck(
      process.execPath,
      [
        tscEntrypoint,
        "-p",
        EXT_DIR,
        "--incremental",
        "--tsBuildInfoFile",
        tsBuildInfo,
        "--pretty",
        "false",
      ],
      EXT_DIR,
    );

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
    // Freshness is owned by the typecheck arm; do not pay a second sync-check.
  });

  it("logs the installed extension version during activation", () => {
    const src = fs.readFileSync(EXT_SRC, "utf8");
    assert.match(src, /context\.extension\.packageJSON/);
    assert.match(src, /soda extension \$\{extensionVersion\(context\)\} activated/);
  });

  it("required SCM commands are all advertised by the sd schema summary", () => {
    // Fixture provenance: live activation failure on kb — capability gate text
    // "Installed sd is missing required command(s): reopen." against sd schema -s.
    const src = fs.readFileSync(EXT_SRC, "utf8");
    const block = src.match(/const REQUIRED_COMMANDS = \[([\s\S]*?)\];/);
    assert.ok(block, "extension must declare REQUIRED_COMMANDS");
    const required = [...block[1].matchAll(/"([^"]+)"/g)].map((entry) => entry[1]);
    const summary = /* SAFETY: asserted as { commandPaths: string[][] }. */ buildSchema("0.1.0", [], true) as { commandPaths: string[][] };
    const advertised = new Set(summary.commandPaths.map((parts) => parts.join(" ")));
    const missing = required.filter((command) => !advertised.has(command));
    assert.deepEqual(
      missing,
      [],
      `Installed sd is missing required command(s): ${missing.join(", ")}.`,
    );
  });

  it("moves files between changelists with sd assign", () => {
    const src = fs.readFileSync(EXT_SRC, "utf8");
    assert.match(
      src,
      /data\(\[\s*["']assign["']/,
      "moveFile must call sd assign after reopen was removed from the public schema",
    );
    assert.doesNotMatch(
      src,
      /["']reopen["']/,
      "extension must not reference removed reopen command",
    );
  });

  it("lists changelists from sd status and never full-tree sd diff", () => {
    // Fixture provenance: kb activation hung ~197s on sd diff for 176 opened files
    // while views showed VS Code's missing data-provider empty state.
    const src = fs.readFileSync(EXT_SRC, "utf8");
    assert.match(
      src,
      /data\(\[\s*["']status["']\s*\]\)/,
      "refresh must list opened files via sd status",
    );
    assert.match(
      src,
      /Loading soda changelists/,
      "tree must show an explicit loading row while the first status snapshot runs",
    );
    assert.match(
      src,
      /createTreeView\([\s\S]*?void Promise\.all\(repositories\.map\(\(repository\) => repository\.refresh\(\)\)\)/,
      "tree providers must register before the first background status refresh",
    );
    assert.doesNotMatch(
      src,
      /data\(\[\s*["']diff["']\s*\]\)/,
      "extension must not call bare full-tree sd diff",
    );
    assert.match(
      src,
      /data\(\[\s*["']diff["']\s*,\s*filePath\s*\]\)/,
      "chunk lookup may path-scope sd diff to one file only",
    );
  });

  it("stops soda work once a folder is not a soda repository", () => {
    const src = fs.readFileSync(EXT_SRC, "utf8");
    assert.match(
      src,
      /if \(!findRepositoryRoot\(folder\.uri\.fsPath\)\)/,
      "activate must skip folders with no git root before spawning sd",
    );
    assert.match(
      src,
      /this\.inactive = true/,
      "refresh must latch ineligible workspaces and skip later sd work",
    );
    assert.match(
      src,
      /if \(this\.stopIfIneligible\(message\)\) \{[\s\S]*?return;\s*\}[\s\S]*showErrorMessage\(`soda refresh failed/,
      "ineligible sd errors must not raise soda refresh failed toasts",
    );
  });
});
