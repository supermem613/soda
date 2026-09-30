import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { buildProgram } from "../dist/cli-main.js";
import { buildSchema } from "../dist/registry.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const target = path.join(root, "rust", "src", "command_contract_catalog.json");

function serialize(command, parentPath = []) {
  const commandPath = command.name() === "sd" ? parentPath : [...parentPath, command.name()];
  const own = command.name() === "sd"
    ? []
    : [{
        path: commandPath,
        arguments: command.registeredArguments.map((argument) => ({
          name: argument.name(),
          required: argument.required,
          variadic: argument.variadic,
        })),
      }];
  return [
    ...own,
    ...command.commands.flatMap((child) => serialize(child, commandPath)),
  ];
}

const executable = path.join(root, "dist", "bundle", "cli.js");
const schemaCommands = buildSchema("generated").commands;
const argumentsByPath = new Map();
for (const command of serialize(buildProgram({}))) {
  const key = command.path.join(" ");
  if (argumentsByPath.has(key)) {
    throw new Error(`duplicate command path in Commander tree: ${key}`);
  }
  argumentsByPath.set(key, command.arguments);
}
const paths = new Set();
for (const command of schemaCommands) {
  const key = command.path.join(" ");
  if (paths.has(key)) {
    throw new Error(`duplicate command path in schema: ${key}`);
  }
  paths.add(key);
}
const commands = schemaCommands.map((command) => {
  const result = spawnSync(process.execPath, [executable, ...command.path, "-h"], {
    cwd: root,
    encoding: "utf8",
    windowsHide: true,
  });
  if (result.status !== 0 || result.stdout !== "") {
    throw new Error(`could not capture help for ${command.path.join(" ")}`);
  }
  const usage = result.stderr
    .split(/\r?\n/)
    .map((line) => line.trim())
    .find((line) => line.startsWith("Usage: sd ") || line.startsWith("sd "));
  if (!usage) {
    throw new Error(`could not locate usage for ${command.path.join(" ")}`);
  }
  const key = command.path.join(" ");
  const rawArgumentContracts = argumentsByPath.has(key)
    ? argumentsByPath.get(key)
    : command.input.positionals.map((argument) => {
        const requiredToken = `<${argument.name}>`;
        const optionalToken = `[${argument.name}]`;
        const requiredVariadicToken = `<${argument.name}...>`;
        const optionalVariadicToken = `[${argument.name}...]`;
        if (
          !usage.includes(requiredToken)
          && !usage.includes(optionalToken)
          && !usage.includes(requiredVariadicToken)
          && !usage.includes(optionalVariadicToken)
        ) {
          throw new Error(`usage does not contain schema argument ${argument.name} for ${key}`);
        }
        return {
          name: argument.name,
          required: argument.required,
          variadic: usage.includes(requiredVariadicToken) || usage.includes(optionalVariadicToken),
        };
      });
  const argumentContracts = rawArgumentContracts.map((argument) => {
    const requiredToken = argument.variadic ? `<${argument.name}...>` : `<${argument.name}>`;
    const optionalToken = argument.variadic ? `[${argument.name}...]` : `[${argument.name}]`;
    return {
      ...argument,
      required: usage.includes(requiredToken)
        ? true
        : usage.includes(optionalToken)
          ? false
          : argument.required,
    };
  });
  return {
    path: command.path,
    help: result.stderr,
    arguments: argumentContracts,
  };
});
const expected = `${JSON.stringify({ commands }, null, 2)}\n`;

if (process.argv.includes("--check")) {
  const actual = fs.readFileSync(target, "utf8");
  if (actual !== expected) {
    console.error("rust/src/command_contract_catalog.json is stale. Run npm run refresh:rust-command-contract.");
    process.exitCode = 1;
  }
} else {
  fs.writeFileSync(target, expected);
}
