import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  isRuntimeNumber
} from "./chunk-2XO6535U.js";

// src/platform/host.ts
import os from "node:os";
var ExitSignal = class extends Error {
  constructor(code) {
    super(`exit:${code}`);
    this.code = code;
    this.name = "ExitSignal";
  }
  code;
};
var productionHost = {
  out: (s) => {
    process.stdout.write(s);
  },
  err: (s) => {
    process.stderr.write(s);
  },
  setExitCode: (code) => {
    process.exitCode = code;
  },
  exit: (code) => process.exit(code),
  homeDir: () => os.homedir(),
  exitCode: () => isRuntimeNumber(process.exitCode) ? process.exitCode : 0,
  outBackpressure: () => {
    if (!process.stdout.writableNeedDrain) {
      return null;
    }
    return new Promise((resolve) => {
      process.stdout.once("drain", resolve);
    });
  }
};
function createCapturingHost(base) {
  let captured = "";
  return {
    host: {
      out: (s) => {
        captured += s;
      },
      err: (s) => base.err(s),
      setExitCode: (code) => base.setExitCode(code),
      exit: (code) => {
        base.setExitCode(code);
        throw new ExitSignal(code);
      },
      homeDir: () => base.homeDir(),
      exitCode: () => base.exitCode(),
      outBackpressure: () => base.outBackpressure?.() ?? null
    },
    output: () => captured
  };
}

export {
  ExitSignal,
  productionHost,
  createCapturingHost
};
