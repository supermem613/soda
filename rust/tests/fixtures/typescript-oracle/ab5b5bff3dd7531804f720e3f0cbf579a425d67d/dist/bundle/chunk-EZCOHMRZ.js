import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  SodaError
} from "./chunk-4KH43DDD.js";

// src/grammar/preprocess.ts
function rejectPublicFlag(token) {
  throw new SodaError({
    sdMessage: `soda: public flag ${token} is not allowed. Use a single-letter flag.`,
    code: "EFLAG",
    hint: "Matrix v5: no --name and no multi-character -word public flags."
  });
}
function preprocessArgv(argv) {
  const globals = {};
  const remaining = [];
  let i = 0;
  let endOfOptions = false;
  while (i < argv.length) {
    const a = argv[i];
    if (endOfOptions) {
      remaining.push(a);
      i += 1;
      continue;
    }
    if (a === "--") {
      remaining.push(a);
      endOfOptions = true;
      i += 1;
      continue;
    }
    if (a === "-z" && argv[0] !== "sidequest") {
      globals.perfEnabled = true;
      i += 1;
      continue;
    }
    if (a === "-Z") {
      globals.verbose = true;
      i += 1;
      continue;
    }
    if (/^--__[A-Za-z0-9-]+$/.test(a)) {
      remaining.push(a);
      i += 1;
      continue;
    }
    if (/^--[A-Za-z]/.test(a)) {
      rejectPublicFlag(a);
    }
    if (/^-[A-Za-z][A-Za-z0-9]+$/.test(a)) {
      rejectPublicFlag(a);
    }
    remaining.push(a);
    i += 1;
  }
  return { globals, remaining };
}

// src/cli/dispatch.ts
var COMMAND_ROUTES = /* @__PURE__ */ new Map([
  ["apply", "artifacts"],
  ["materialize", "artifacts"],
  ["pack", "artifacts"],
  ["review", "artifacts"],
  ["tdiff", "artifacts"],
  ["vdiff", "artifacts"],
  ["change", "change"],
  ["abort", "change"],
  ["chunk", "change"],
  ["continue", "change"],
  ["assign", "change"],
  ["resolve", "change"],
  ["revert", "change"],
  ["shelf", "change"],
  ["submit", "change"],
  ["unsubmit", "change"],
  ["reword", "history"],
  ["describe", "history"],
  ["annotate", "history"],
  ["filelog", "history"],
  ["history", "history"],
  ["files", "history"],
  ["label", "history"],
  ["labels", "history"],
  ["print", "history"],
  ["redo", "history"],
  ["undo", "history"],
  ["config", "meta"],
  ["doctor", "meta"],
  ["repair", "meta"],
  ["journal", "meta"],
  ["report", "meta"],
  ["recovery", "meta"],
  ["schema", "meta"],
  ["update", "meta"],
  ["clone", "repo"],
  ["connect", "repo"],
  ["init", "repo"],
  ["uninit", "repo"],
  ["merge", "repo"],
  ["pull", "repo"],
  ["push", "repo"],
  ["clean", "repo"],
  ["rewind", "repo"],
  ["stream", "repo"],
  ["sync", "repo"],
  ["sidequest", "sidequest"],
  ["opened", "worktree"],
  ["status", "worktree"],
  ["diff", "worktree"],
  ["chunks", "worktree"],
  ["conflicts", "worktree"]
]);
function classifyCliDispatch(argv) {
  const { globals, remaining } = preprocessArgv(argv);
  const command = remaining[0];
  const route = command ? COMMAND_ROUTES.get(command) : void 0;
  if (route) {
    return { kind: "route", route, globals, remaining };
  }
  return { kind: "main", globals, remaining };
}
async function loadCliRoute(route) {
  switch (route) {
    case "artifacts":
      return import("./artifacts-6BI2CFYG.js");
    case "change":
      return import("./change-SASZMQBE.js");
    case "history":
      return import("./history-M2LIBD2A.js");
    case "meta":
      return import("./meta-6KJURWUJ.js");
    case "repo":
      return import("./repo-7CX4PJYB.js");
    case "sidequest":
      return import("./sidequest-T3JXLNDV.js");
    case "worktree":
      return import("./worktree-QW5IBUZH.js");
  }
}

export {
  COMMAND_ROUTES,
  classifyCliDispatch,
  loadCliRoute
};
