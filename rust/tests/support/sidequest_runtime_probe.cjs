"use strict";

const { spawn } = require("node:child_process");

const mode = process.argv[2];

if (mode === "success") {
  process.stdout.write("probe stdout\n");
  process.stderr.write("probe stderr\n");
} else if (mode === "nonzero") {
  process.stderr.write("probe nonzero\n");
  process.exitCode = 23;
} else if (mode === "hold") {
  setInterval(() => {}, 1000);
} else if (mode === "descendant-child") {
  process.send({ ready: true });
  setInterval(() => {}, 1000);
} else if (mode === "descendant") {
  const child = spawn(process.execPath, [__filename, "descendant-child"], {
    stdio: ["ignore", "inherit", "inherit", "ipc"],
  });
  child.on("message", (message) => {
    if (message && message.ready === true) {
      process.stdout.write("descendant ready\n");
      process.exit(0);
    }
  });
  child.on("error", (error) => {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  });
} else {
  process.stderr.write(`unknown probe mode: ${String(mode)}\n`);
  process.exitCode = 64;
}
