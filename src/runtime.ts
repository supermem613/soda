import path from "node:path";
import fs from "node:fs";
import type { SdContext } from "./context.js";
import { ResultSet } from "./domain/ResultSet.js";
import { StructuredResult } from "./domain/StructuredResult.js";
import { formatErrorJson, formatResultOrStructured } from "./formatters/index.js";
import { SodaError } from "./errors.js";
import { buildContext } from "./context.js";
import type { SdGlobalOpts } from "./domain/types.js";
import { DEPOT_PREFIX, workspaceToDepot, depotToWorkspace, depotToRepoRel } from "./domain/depotPath.js";
import { guardedMutation } from "./workspace/carryJournal.js";

export { depotToRepoRel };

/**
 * Standardized command runner. Builds context, runs the command, formats
 * the ResultSet, writes to stdout. SodaError → exit non-zero with formatted
 * error.
 */
export async function runCommand(
  name: string,
  globals: SdGlobalOpts,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
): Promise<void> {
  let ctx: SdContext;
  try {
    ctx = await buildContext({ cwd: process.cwd(), globals });
  } catch (err) {
    return handleError(name, err);
  }

  if (ctx.reconcileReport.message) {
    process.stderr.write(`${ctx.reconcileReport.message}\n`);
  }

  try {
    const rs = await fn(ctx);
    process.stdout.write(formatResultOrStructured(rs));
  } catch (err) {
    return handleError(name, err);
  }
}

/**
 * Command runner for verbs that move HEAD or overwrite worktree bytes. Wraps the
 * command in the per-worktree carry guard and refuses atomically if an
 * interrupted carry journal is present, so a concurrent same-worktree pull cannot
 * write the journal in the gap between the gate and the mutation. Non-mutating
 * read commands stay on plain runCommand.
 */
export async function runMutatingCommand(
  name: string,
  globals: SdGlobalOpts,
  action: string,
  fn: (ctx: SdContext) => Promise<ResultSet | StructuredResult>,
): Promise<void> {
  return runCommand(name, globals, (ctx) =>
    guardedMutation(ctx.workspaceDir, ctx.wtName, action, () => fn(ctx)),
  );
}

function handleError(name: string, err: unknown): void {
  if (err instanceof SodaError) {
    process.stdout.write(formatErrorJson(name, err));
    process.exit(err.exitCode);
  }
  const msg = err instanceof Error ? err.message : String(err);
  process.stderr.write(`soda: internal error: ${msg}\n`);
  process.exit(2);
}

/**
 * Resolve a file argument (which may be a depot path, workspace-relative,
 * absolute, or contain wildcards) to a list of workspace absolute paths.
 *
 * Only literal paths today; no wildcards. Wildcard expansion
 * (//depot/..., `dir/...`, `*.cpp`) is a planned follow-up.
 */
export function resolveFileArg(arg: string, ctx: SdContext): string {
  if (arg.startsWith(DEPOT_PREFIX)) {
    return depotToWorkspace(arg, ctx.repoRoot);
  }
  if (path.isAbsolute(arg)) {
    return arg;
  }
  return path.resolve(process.cwd(), arg);
}

export function toDepotPath(absPath: string, ctx: SdContext): string {
  return workspaceToDepot(absPath, ctx.repoRoot);
}

export function repoRelative(absPath: string, ctx: SdContext): string {
  return path.relative(ctx.repoRoot, absPath).split("\\").join("/");
}

export function fileExists(p: string): boolean {
  try {
    return fs.statSync(p).isFile();
  } catch {
    return false;
  }
}

export function assertNotSymlink(p: string, displayPath: string): void {
  let stat: fs.Stats;
  try {
    stat = fs.lstatSync(p);
  } catch {
    return;
  }
  if (stat.isSymbolicLink()) {
    throw new SodaError({
      sdMessage: `${displayPath} - symbolic links are not supported.`,
      hint: "Use git directly for symlink changes.",
    });
  }
}
