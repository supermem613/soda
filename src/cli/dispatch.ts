import { preprocessArgv } from "../grammar/preprocess.js";
import type { SdGlobalOpts } from "../domain/types.js";

export type CliRoute = "artifacts" | "change" | "history" | "meta" | "prompt" | "repo" | "worktree";

export interface MainDispatch {
  kind: "main";
  globals: SdGlobalOpts;
  remaining: string[];
}

export interface RouteDispatch {
  kind: "route";
  route: CliRoute;
  globals: SdGlobalOpts;
  remaining: string[];
}

export type CliDispatch = MainDispatch | RouteDispatch;

const COMMAND_ROUTES = new Map<string, CliRoute>([
  ["apply", "artifacts"],
  ["materialize", "artifacts"],
  ["pack", "artifacts"],
  ["vdiff", "artifacts"],
  ["change", "change"],
  ["chunk", "change"],
  ["reopen", "change"],
  ["resolve", "change"],
  ["revert", "change"],
  ["shelve", "change"],
  ["submit", "change"],
  ["unshelve", "change"],
  ["changes", "history"],
  ["describe", "history"],
  ["filelog", "history"],
  ["files", "history"],
  ["label", "history"],
  ["labels", "history"],
  ["log", "history"],
  ["print", "history"],
  ["undo", "history"],
  ["config", "meta"],
  ["doctor", "meta"],
  ["schema", "meta"],
  ["update", "meta"],
  ["prompt", "prompt"],
  ["branch", "repo"],
  ["goto", "repo"],
  ["merge", "repo"],
  ["pull", "repo"],
  ["push", "repo"],
  ["restore", "repo"],
  ["stream", "repo"],
  ["switch", "repo"],
  ["sync", "repo"],
  ["opened", "worktree"],
  ["status", "worktree"],
  ["diff", "worktree"],
  ["chunks", "worktree"],
  ["conflicts", "worktree"],
]);

export function classifyCliDispatch(argv: string[]): CliDispatch {
  const { globals, remaining } = preprocessArgv(argv);
  const command = remaining[0];
  const route = command ? COMMAND_ROUTES.get(command) : undefined;
  if (route) {
    return { kind: "route", route, globals, remaining };
  }

  return { kind: "main", globals, remaining };
}

export async function loadCliRoute(route: CliRoute): Promise<{
  runCliRoute: (globals: SdGlobalOpts, remaining: string[]) => Promise<void>;
}> {
  switch (route) {
    case "artifacts":
      return import("../cli-routes/artifacts.js");
    case "change":
      return import("../cli-routes/change.js");
    case "history":
      return import("../cli-routes/history.js");
    case "meta":
      return import("../cli-routes/meta.js");
    case "prompt":
      return import("../cli-routes/prompt.js");
    case "repo":
      return import("../cli-routes/repo.js");
    case "worktree":
      return import("../cli-routes/worktree.js");
  }
}
