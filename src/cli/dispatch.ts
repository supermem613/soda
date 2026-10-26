import { preprocessArgv } from "../grammar/preprocess.js";
import type { SdGlobalOpts } from "../domain/types.js";

export type CliRoute = "artifacts" | "change" | "history" | "meta" | "repo" | "sidequest" | "worktree";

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

export const COMMAND_ROUTES = new Map<string, CliRoute>([
  ["add", "change"],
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
    case "repo":
      return import("../cli-routes/repo.js");
    case "sidequest":
      return import("../cli-routes/sidequest.js");
    case "worktree":
      return import("../cli-routes/worktree.js");
  }
}
