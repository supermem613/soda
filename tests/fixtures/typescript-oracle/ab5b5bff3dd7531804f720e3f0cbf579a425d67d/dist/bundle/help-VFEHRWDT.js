import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  renderCommandHelp
} from "./chunk-T4OX5XQH.js";
import "./chunk-KDEFQEAM.js";
import "./chunk-EZCOHMRZ.js";
import "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/commands/help.ts
function resolveHelpOutput(globals) {
  const host = (
    /* SAFETY: asserted as { isTTY?: boolean; columns?: number } | undefined. */
    globals.host
  );
  return {
    columns: host?.columns ?? process.stderr.columns,
    isTTY: host?.isTTY ?? process.stderr.isTTY === true
  };
}
function registerHelp(globals, program) {
  return async (topic) => {
    const io = globals.host ?? productionHost;
    if (!topic) {
      io.err(program.helpInformation());
      return;
    }
    const sub = program.commands.find((c) => c.name() === topic);
    if (!sub) {
      io.err(`unknown topic: ${topic}
`);
      io.setExitCode(1);
      return;
    }
    const helpText = renderCommandHelp(topic, resolveHelpOutput(globals));
    io.err(helpText);
  };
}
export {
  registerHelp
};
