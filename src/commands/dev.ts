import { productionHost } from "../platform/host.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { disableDeveloperGitInterlock, enableDeveloperGitInterlock, inspectDeveloperGitInterlock } from "../git/interlock.js";
import { findRepoRoot } from "../workspace/paths.js";

export interface DevCommandOptions {
  kind: "git-interlock";
  action: "disable" | "enable" | "status";
  reason?: string;
}

function resolveRepoRoot(globals: SdGlobalOpts): string {
  return findRepoRoot(globals.workingDir ?? process.cwd());
}

function handleGitInterlockCommand(opts: DevCommandOptions, repoRoot: string, globals: SdGlobalOpts): void {
  const io = globals.host ?? productionHost;
  if (opts.action === "disable") {
    const state = disableDeveloperGitInterlock(repoRoot, opts.reason ?? "developer bypass");
    io.out(`git interlock: disabled for developer${state.reason ? `; reason=${state.reason}` : ""}\n`);
    return;
  }
  if (opts.action === "enable") {
    enableDeveloperGitInterlock(repoRoot);
    io.out("git interlock: enabled\n");
    return;
  }
  const state = inspectDeveloperGitInterlock(repoRoot);
  io.out(`git interlock: ${state.disabled ? "disabled for developer" : "enabled"}${state.reason ? `; reason=${state.reason}` : ""}\n`);
}

export function devCommand(opts: DevCommandOptions, globals: SdGlobalOpts): void {
  const io = globals.host ?? productionHost;
  try {
    const repoRoot = resolveRepoRoot(globals);
    if (opts.kind === "git-interlock") {
      handleGitInterlockCommand(opts, repoRoot, globals);
      return;
    }
  } catch (err) {
    io.err(`soda: unable to resolve repo root: ${(err as Error).message}\n`);
    io.setExitCode(1);
    return;
  }

  io.err("soda: unsupported developer command\n");
  io.setExitCode(1);
}
