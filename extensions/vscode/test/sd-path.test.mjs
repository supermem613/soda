import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import vm from "node:vm";
import ts from "typescript";

const filename = new URL("../src/extension.ts", import.meta.url);
const source = ts.createSourceFile(filename.pathname, fs.readFileSync(filename, "utf8"), ts.ScriptTarget.Latest, true);
const functions = new Set(["getSdPath", "getDefaultWindowsSdShim", "createSdSpawnCommand", "commandLine", "quoteCmdArg"]);
const boundary = source.statements
  .filter((node) => ts.isFunctionDeclaration(node) && functions.has(node.name?.text))
  .map((node) => node.getText(source))
  .join("\n");

// Test the real command boundary without starting a VS Code extension host.
function spawnCommand(configured) {
  const code = ts.transpileModule(`${boundary}\ncreateSdSpawnCommand(getSdPath(), ["status", "-s"]);`, {
    compilerOptions: { target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const result = vm.runInNewContext(code, {
    vscode: {
      workspace: {
        getConfiguration: () => ({ get: (_name, fallback) => configured ?? fallback }),
      },
    },
    fs: { existsSync: () => true },
    os: { homedir: () => "C:\\Users\\fixture" },
    path: path.win32,
    process: { platform: "win32" },
  });
  return JSON.parse(JSON.stringify(result));
}

test("default Windows command uses sd from PATH even when an npm shim exists", () => {
  assert.deepEqual(spawnCommand(), {
    executable: "sd",
    args: ["status", "-s"],
    display: "sd status -s",
  });
});

test("configured executable paths stay authoritative", () => {
  const configured = "C:\\Program Files\\Soda\\sd.exe";
  assert.deepEqual(spawnCommand(configured), {
    executable: configured,
    args: ["status", "-s"],
    display: `${configured} status -s`,
  });
});

test("whitespace-only sdPath falls back to sd on PATH", () => {
  assert.deepEqual(spawnCommand("   "), {
    executable: "sd",
    args: ["status", "-s"],
    display: "sd status -s",
  });
});

test("VS Code extension targets Node 26", () => {
  const manifest = JSON.parse(
    fs.readFileSync(new URL("../package.json", import.meta.url), "utf8"),
  );
  assert.equal(manifest.engines?.node, ">=26.0.0");
  assert.match(manifest.devDependencies?.["@types/node"] ?? "", /^\^26\./);
});
