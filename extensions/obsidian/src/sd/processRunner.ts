import { spawn } from "node:child_process";
import type { ProcessRunner } from "./types.ts";

export function createProcessRunner(): ProcessRunner {
  return (command) =>
    new Promise((resolve) => {
      const child = spawn(command.executable, command.args, {
        cwd: command.cwd,
        env: process.env,
        windowsHide: true,
      });
      const stdout: Buffer[] = [];
      const stderr: Buffer[] = [];
      child.stdout.on("data", (chunk: Buffer) => stdout.push(chunk));
      child.stderr.on("data", (chunk: Buffer) => stderr.push(chunk));
      child.on("error", (error) =>
        resolve({ status: null, stdout: "", stderr: "", error }),
      );
      child.on("close", (status) =>
        resolve({
          status,
          stdout: Buffer.concat(stdout).toString("utf8"),
          stderr: Buffer.concat(stderr).toString("utf8"),
        }),
      );
    });
}
