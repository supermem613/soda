import { createRequire, syncBuiltinESMExports } from "node:module";

const require = createRequire(`${process.cwd()}\\test\\no-subprocess-guard.mjs`);
const childProcess = require("node:child_process");

function target(args) {
  const [command, commandArgs] = args;
  const renderedArgs = Array.isArray(commandArgs) ? ` ${commandArgs.join(" ")}` : "";
  return typeof command === "string" ? `${command}${renderedArgs}` : "<unknown>";
}

function blocked(name) {
  return (...args) => {
    throw new Error(
      `Blocked subprocess in test: child_process.${name}(${target(args)}). ` +
      "Tests must run through the in-memory PAL. Move real process coverage to an explicit non-default harness before re-enabling it.",
    );
  };
}

for (const name of ["exec", "execFile", "execFileSync", "execSync", "fork", "spawn", "spawnSync"]) {
  childProcess[name] = blocked(name);
}

syncBuiltinESMExports();
