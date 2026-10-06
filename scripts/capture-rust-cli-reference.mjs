import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const [referenceCli, writeFlag, ...extra] = process.argv.slice(2);
if (!referenceCli || writeFlag !== "--write" || extra.length > 0) {
  throw new Error("Usage: node scripts/capture-rust-cli-reference.mjs <reference-cli.js> --write");
}
const cli = fs.realpathSync(referenceCli);
const bundle = path.dirname(cli);
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const destination = path.join(root, "rust", "tests", "fixtures", "cli-reference.json");

function bundleIdentity() {
  return fs.readdirSync(bundle).filter((file) => file.endsWith(".js")).sort().map((file) => {
    const bytes = fs.readFileSync(path.join(bundle, file));
    return { file, bytes: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") };
  });
}

async function invoke(args) {
  const base = fs.mkdtempSync(path.join(os.tmpdir(), "soda-cli-reference-"));
  const home = path.join(base, "home");
  const cwd = path.join(base, "repo");
  fs.mkdirSync(home);
  fs.mkdirSync(cwd);
  const gitConfig = path.join(home, "empty.gitconfig");
  fs.writeFileSync(gitConfig, "");
  const env = {
    ...process.env,
    HOME: home,
    USERPROFILE: home,
    LOCALAPPDATA: home,
    GIT_CONFIG_GLOBAL: gitConfig,
    GIT_CONFIG_SYSTEM: gitConfig,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_TERMINAL_PROMPT: "0",
    GIT_AUTHOR_DATE: "1700000000 +0000",
    GIT_COMMITTER_DATE: "1700000000 +0000",
  };
  async function run(program, argv) {
    const child = spawn(program, argv, {
      cwd,
      shell: false,
      env,
    });
    const stdout = [];
    const stderr = [];
    child.stdout.on("data", (part) => stdout.push(part));
    child.stderr.on("data", (part) => stderr.push(part));
    const exitCode = await new Promise((resolve, reject) => {
      child.on("error", reject);
      child.on("close", (status, signal) => {
        if (signal || status === null) reject(new Error(`reference terminated: ${signal}`));
        else resolve(status);
      });
    });
    return { exitCode, stdout: Buffer.concat(stdout).toString("utf8"), stderr: Buffer.concat(stderr).toString("utf8") };
  }
  try {
    for (const gitArgs of [
      ["init", "-q", "-b", "main"],
      ["config", "user.name", "Soda Contract"],
      ["config", "user.email", "soda-contract@example.invalid"],
      ["config", "core.autocrlf", "false"],
      ["commit", "-q", "--allow-empty", "-m", "CLI contract base"],
    ]) {
      const result = await run("git", gitArgs);
      assert.equal(result.exitCode, 0, result.stderr);
    }
    const init = await run(process.execPath, [cli, "init"]);
    assert.equal(init.exitCode, 0, init.stdout + init.stderr);
    const result = await run(process.execPath, [cli, ...args]);
    return { args, paths: { cwd, home }, ...result };
  } finally {
    fs.rmSync(base, { recursive: true });
  }
}

const before = bundleIdentity();
const schema = await invoke(["schema"]);
assert.equal(schema.exitCode, 0, schema.stderr);
const catalog = JSON.parse(schema.stdout);
assert.ok(Array.isArray(catalog.commands), "reference schema must have command paths");
const cases = [];
async function capture(group, commands) {
  for (const args of commands) {
    cases.push({ group, ...await invoke(args) });
  }
}

await capture("arity", [
  ["abort", "extra"], ["continue", "extra"], ["assign"], ["chunk"],
  ["doctor", "bogus"], ["dev", "bogus"], ["hooks", "bogus"],
  ["review", "bogus"], ["sidequest", "bogus"], ["status", "extra"],
]);
await capture("global", [
  [], ["-h"], ["--help"], ["help"], ["help", "status"],
  ["help", "not-a-command"], ["status", "-h"], ["status", "--help"],
  ["schema", "--nope"], ["-ztag", "status"], ["-z", "-V"],
  ["-Z", "-V"], ["not-a-command"],
]);
await capture("inventory", [
  ["abort", "-h"], ["continue", "-h"], ["reopen"], ["reopen", "-h"],
]);
cases.push({ group: "schema", ...schema });
await capture("schema", [["schema", "-s"], ["schema", "status"], ["schema", "shelf", "restore"]]);
await capture("help", catalog.commands.map((command) => [...command.path, "-h"]));
assert.deepEqual(bundleIdentity(), before, "reference bundle changed during capture");
const record = {
  reference: {
    capturedAt: new Date().toISOString(),
    approvedBy: "Marcus Markiewicz",
    provider: "external TypeScript soda checkout",
    cliVersion: catalog.cliVersion,
    nodeVersion: process.version,
    bundleFiles: before,
    refreshPolicy: "Explicit reviewed capture only. Tests never regenerate expectations.",
  },
  cases,
};
fs.writeFileSync(destination, `${JSON.stringify(record, null, 2)}\n`);
console.log(JSON.stringify({ destination, cases: cases.length, commands: catalog.commands.length, bundleFiles: before.length, version: catalog.cliVersion }));
