const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");

const [bare, home, log] = process.argv.slice(2);
if (!bare || !home || !log || ![bare, home, log].every(path.isAbsolute)) {
  throw new Error("SSH_SETUP: explicit owned server paths are required");
}
const request = process.env.SSH_ORIGINAL_COMMAND;
const record = (data) => fs.appendFileSync(log, JSON.stringify(data) + "\n");
if (request === "probe") {
  record({ request, status: "authenticated" });
  process.exit(0);
}
const services = new Map([
  ["git-upload-pack '/remote.git'", "upload-pack"],
  ["git-receive-pack '/remote.git'", "receive-pack"],
]);
const service = services.get(request);
if (!service) {
  record({ request, status: "rejected-command" });
  throw new Error("SSH_SETUP: unexpected owned SSH command");
}
const env = {
  ...process.env,
  HOME: home,
  USERPROFILE: home,
  LOCALAPPDATA: home,
  GIT_CONFIG_GLOBAL: path.join(home, "empty.gitconfig"),
  GIT_CONFIG_SYSTEM: path.join(home, "empty.gitconfig"),
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_TERMINAL_PROMPT: "0",
};
delete env.NODE_OPTIONS;
delete env.NODE_PATH;
record({ request, service, bare, cwd: home, status: "started" });
const child = spawn("git", [service, bare], {
  cwd: home,
  env,
  stdio: "inherit",
  shell: false,
  windowsHide: true,
});
child.on("error", (error) => {
  record({ request, status: "spawn-error", message: error.message });
  console.error("SSH_SETUP: owned Git service did not start");
  process.exitCode = 1;
});
child.on("exit", (code, signal) => {
  record({ request, status: "finished", code, signal });
  if (signal || code === null) {
    console.error("SSH_SETUP: owned Git service terminated without an exit code");
    process.exitCode = 1;
  } else {
    process.exitCode = code;
  }
});
