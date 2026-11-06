import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  disableDeveloperGitInterlock,
  enableDeveloperGitInterlock,
  inspectDeveloperGitInterlock
} from "./chunk-25AFDZPO.js";
import {
  readPerfToggle,
  writePerfToggle
} from "./chunk-3MS64B5W.js";
import {
  findRepoRoot
} from "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/commands/dev.ts
function resolveRepoRoot(globals) {
  return findRepoRoot(globals.workingDir ?? process.cwd());
}
function handleGitInterlockCommand(opts, repoRoot, globals) {
  const io = globals.host ?? productionHost;
  if (opts.action === "disable") {
    const state2 = disableDeveloperGitInterlock(repoRoot, opts.reason ?? "developer bypass");
    io.out(`git interlock: disabled for developer${state2.reason ? `; reason=${state2.reason}` : ""}
`);
    return;
  }
  if (opts.action === "enable") {
    enableDeveloperGitInterlock(repoRoot);
    io.out("git interlock: enabled\n");
    return;
  }
  const state = inspectDeveloperGitInterlock(repoRoot);
  io.out(`git interlock: ${state.disabled ? "disabled for developer" : "enabled"}${state.reason ? `; reason=${state.reason}` : ""}
`);
}
function handlePerfToggleCommand(opts, repoRoot, globals) {
  const io = globals.host ?? productionHost;
  if (opts.action === "on") {
    writePerfToggle(repoRoot, true);
    io.out("perf: on\n");
    return;
  }
  if (opts.action === "off") {
    writePerfToggle(repoRoot, false);
    io.out("perf: off\n");
    return;
  }
  const enabled = readPerfToggle(repoRoot);
  io.out(`perf: ${enabled ? "on" : "off"}
`);
}
function devCommand(opts, globals) {
  const io = globals.host ?? productionHost;
  try {
    const repoRoot = resolveRepoRoot(globals);
    if (opts.kind === "git-interlock") {
      handleGitInterlockCommand(opts, repoRoot, globals);
      return;
    }
    if (opts.kind === "perf") {
      handlePerfToggleCommand(opts, repoRoot, globals);
      return;
    }
  } catch (err) {
    io.err(`soda: unable to resolve repo root: ${/* SAFETY: asserted as Error. */
    err.message}
`);
    io.setExitCode(1);
    return;
  }
  io.err("soda: unsupported developer command\n");
  io.setExitCode(1);
}
export {
  devCommand
};
