const fs = require("node:fs");

const args = process.argv.slice(2);
const manager = args[args.indexOf("--manager") + 1];
const logPath = args[args.indexOf("--log") + 1];
const configPath = args[args.indexOf("--config") + 1];
const separator = args.indexOf("--");
if (!manager || !logPath || !configPath || separator < 0) {
  throw new Error("invalid owned fake package-manager invocation");
}

const config = JSON.parse(fs.readFileSync(configPath, "utf8"));
const invocation = {
  manager,
  argv: args.slice(separator + 1),
  cwd: process.cwd(),
  exitCode: config.exitCode,
  stdout: config.stdout,
  stderr: config.stderr,
};
fs.appendFileSync(logPath, `${JSON.stringify(invocation)}\n`, "utf8");
if (config.stdout) process.stdout.write(config.stdout);
if (config.stderr) process.stderr.write(config.stderr);
process.exitCode = config.exitCode;
