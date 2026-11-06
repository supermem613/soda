import { fork } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const [root, mode] = process.argv.slice(2);
if (!root || !mode) {
  throw new Error("owned checkout probe requires root and mode");
}

const ownedRoot = fs.realpathSync(root);
const cwd = fs.realpathSync(process.cwd());
if (cwd !== ownedRoot) {
  throw new Error(`owned checkout probe escaped fixture: ${cwd}`);
}

process.stderr.write(
  `${JSON.stringify({
    cwd,
    pid: process.pid,
    mode,
    HOME: process.env.HOME ?? null,
    USERPROFILE: process.env.USERPROFILE ?? null,
    LOCALAPPDATA: process.env.LOCALAPPDATA ?? null,
    GIT_CONFIG_GLOBAL: process.env.GIT_CONFIG_GLOBAL ?? null,
    GIT_CONFIG_SYSTEM: process.env.GIT_CONFIG_SYSTEM ?? null,
    GIT_CONFIG_NOSYSTEM: process.env.GIT_CONFIG_NOSYSTEM ?? null,
    GIT_TERMINAL_PROMPT: process.env.GIT_TERMINAL_PROMPT ?? null,
    nodeOptionsPresent: process.env.NODE_OPTIONS !== undefined,
    nodePathPresent: process.env.NODE_PATH !== undefined,
  })}\n`,
);

function packet(bytes) {
  const header = Buffer.from((bytes.length + 4).toString(16).padStart(4, "0"));
  return Buffer.concat([header, bytes]);
}

function sendBadGreeting() {
  fs.writeSync(1, packet(Buffer.from("git-filter-wrong\n")));
  fs.writeSync(1, packet(Buffer.from("version=2\n")));
  fs.writeSync(1, Buffer.from("0000"));
}

async function waitForInputClose() {
  for await (const _chunk of process.stdin) {
    // The host deliberately closes stdin or terminates this owned process.
  }
}

if (mode === "clean") {
  const bytes = fs.readFileSync(0);
  process.stdout.write(bytes.subarray(5));
} else if (mode === "smudge") {
  const bytes = fs.readFileSync(0);
  process.stdout.write(Buffer.concat([Buffer.from("WORK:"), bytes]));
} else if (mode === "fail") {
  fs.readFileSync(0);
  process.stderr.write("owned required filter failed");
  process.exitCode = 23;
} else if (mode === "process") {
  const delegate = path.join(path.dirname(fileURLToPath(import.meta.url)), "checkout_filter_fixture.mjs");
  process.argv = [process.execPath, delegate, "process"];
  await import(pathToFileURL(delegate).href);
} else if (mode === "badhello") {
  sendBadGreeting();
  await waitForInputClose();
} else if (mode === "badhello-descendant") {
  const helper = fileURLToPath(import.meta.url);
  const child = fork(helper, [root, "watch-grandchild"], {
    cwd: root,
    env: process.env,
    stdio: ["inherit", "inherit", "inherit", "ipc"],
  });
  const ready = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code, signal) => {
      reject(new Error(`owned descendant exited before ready: ${code}/${signal}`));
    });
    child.on("message", (message) => {
      if (message?.type === "ready" && Number.isInteger(message.pid)) {
        resolve(message.pid);
      }
    });
  });
  process.stderr.write(`${JSON.stringify({ descendantReady: ready })}\n`);
  sendBadGreeting();
  await waitForInputClose();
} else if (mode === "watch-grandchild") {
  fs.watch(ownedRoot, () => {});
  if (typeof process.send !== "function") {
    throw new Error("owned descendant has no IPC channel");
  }
  process.send({ type: "ready", pid: process.pid });
} else {
  throw new Error(`unknown owned checkout probe mode: ${mode}`);
}
