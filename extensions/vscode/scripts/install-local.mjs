import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const extensionRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const packageJsonPath = path.join(extensionRoot, "package.json");
const manifest = JSON.parse(fs.readFileSync(packageJsonPath, "utf8"));
const packageName = `${manifest.name}-${manifest.version}.vsix`;
const packagePath = path.join(extensionRoot, "dist", packageName);
const codeCommand = readCodeCommand(process.argv.slice(2));

runNpm(["--no-update-notifier", "run", "compile"]);
run(process.execPath, [path.join(extensionRoot, "node_modules", "@vscode", "vsce", "vsce"), "package", "--out", packagePath, "--allow-missing-repository"]);
runCode(codeCommand, ["--install-extension", packagePath, "--force"]);

console.log(`Installed ${manifest.displayName ?? manifest.name} ${manifest.version} from ${packagePath}`);

function readCodeCommand(args) {
  const codeIndex = args.indexOf("--code");
  if (codeIndex === -1) {
    return process.platform === "win32" ? "code.cmd" : "code";
  }
  const value = args[codeIndex + 1];
  if (!value) {
    throw new Error("--code requires a VS Code CLI command or path.");
  }
  return value;
}

function runCode(command, args) {
  if (process.platform !== "win32") {
    run(command, args);
    return;
  }
  run("cmd.exe", ["/d", "/s", "/c", `call ${commandLine([command, ...args])}`]);
}

function runNpm(args) {
  if (process.platform !== "win32") {
    run("npm", args);
    return;
  }
  run("cmd.exe", ["/d", "/s", "/c", `call ${commandLine(["npm", ...args])}`]);
}

function commandLine(args) {
  return args.map(quoteCmdArg).join(" ");
}

function quoteCmdArg(value) {
  const text = String(value);
  if (/^[A-Za-z0-9_.:\\/-]+$/.test(text)) {
    return text;
  }
  return `"${text.replace(/"/g, "\\\"")}"`;
}

function run(command, args) {
  console.log(`> ${command} ${args.join(" ")}`);
  const result = cp.spawnSync(command, args, {
    cwd: extensionRoot,
    stdio: "inherit",
    shell: false,
  });

  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    throw new Error(`${command} exited with code ${result.status ?? "unknown"}.`);
  }
}
