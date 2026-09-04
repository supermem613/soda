import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { isRuntimeString } from "./runtime-type.mjs";

const GRITS_PACKAGE_NAME = "@supermem613/grits";
const sodaRoot = path.resolve(fileURLToPath(new URL("..", import.meta.url)));
const sodaCli = path.join(sodaRoot, "dist", "bundle", "cli.js");

function fail(message) {
  console.error(`soda: ${message}`);
  process.exitCode = 1;
}

function run(command, args, cwd, capture = false) {
  const result = spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    stdio: capture ? ["inherit", "pipe", "inherit"] : "inherit",
  });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    throw new Error(`${command} ${args.join(" ")} exited with code ${result.status ?? "unknown"}`);
  }
  return capture ? result.stdout : "";
}

function runNpm(args, cwd, capture = false) {
  const npmExecPath = process.env.npm_execpath;
  if (!isRuntimeString(npmExecPath) || npmExecPath.length === 0) {
    throw new Error("npm_execpath is unavailable; run this command through npm");
  }
  return run(process.execPath, [npmExecPath, ...args], cwd, capture);
}

function readPackageName(packagePath) {
  if (!fs.existsSync(packagePath)) {
    throw new Error(`grits dogfood package not found at ${packagePath}`);
  }
  const manifest = JSON.parse(fs.readFileSync(packagePath, "utf8"));
  if (manifest.name !== GRITS_PACKAGE_NAME) {
    throw new Error(`expected ${packagePath} to declare package name ${GRITS_PACKAGE_NAME}`);
  }
}

function setEnabled(enabled) {
  if (!fs.existsSync(sodaCli)) {
    throw new Error(`Soda bundle not found at ${sodaCli}; run npm run build first`);
  }
  run(process.execPath, [sodaCli, "config", "set", "grits.enabled", enabled ? "true" : "false", "-p"], sodaRoot);
}

function dogfood(gritsRoot) {
  const packagePath = path.join(gritsRoot, "package.json");
  readPackageName(packagePath);

  const packDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-grits-dogfood-"));
  try {
    runNpm(["run", "build"], gritsRoot);
    const packOutput = runNpm(["pack", "--json", "--pack-destination", packDir], gritsRoot, true);
    const packResult = JSON.parse(packOutput);
    const filename = packResult[0]?.filename;
    if (!isRuntimeString(filename) || filename.length === 0) {
      throw new Error("npm pack did not report a grits package filename");
    }

    runNpm(["install", "--no-save", "--package-lock=false", path.join(packDir, filename)], sodaRoot);
    runNpm(["run", "build"], sodaRoot);
    setEnabled(true);
    run(process.execPath, [sodaCli, "schema", "-s"], sodaRoot);
    runNpm(["link"], sodaRoot);
  } finally {
    fs.rmSync(packDir, { recursive: true, force: true });
  }

  console.log(`soda: grits dogfood enabled from ${gritsRoot}`);
}

function main(args) {
  if (args.length === 1 && args[0] === "--off") {
    setEnabled(false);
    console.log("soda: grits dogfood disabled");
    return;
  }
  if (args.length > 1 || args[0]?.startsWith("-")) {
    throw new Error("usage: npm run dogfood:grits:on -- [grits-checkout] or npm run dogfood:grits:off");
  }
  dogfood(path.resolve(args[0] ?? path.join(os.homedir(), "repos", "grits")));
}

try {
  main(process.argv.slice(2));
} catch (error) {
  fail(error instanceof Error ? error.message : String(error));
}
