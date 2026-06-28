import { readLatest, readRecords } from "../blackbox/log.js";
import { blackboxDir } from "../blackbox/paths.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { formatErrorJson, formatStructured } from "../formatters/index.js";
import { productionHost } from "../platform/host.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";

interface BlackboxOptions {
  limit?: string;
}

export function registerBlackbox(globals: SdGlobalOpts) {
  return async (op: string | undefined, opts: BlackboxOptions) => {
    const io = globals.host ?? productionHost;
    try {
      const rs = runBlackbox(globals, op, opts);
      io.out(formatStructured(rs));
    } catch (err) {
      if (err instanceof SodaError) {
        io.out(formatErrorJson("blackbox", err));
        io.exit(err.exitCode);
      }
      const msg = err instanceof Error ? err.message : String(err);
      io.err(`soda: internal error: ${msg}\n`);
      io.exit(2);
    }
  };
}

export function runBlackbox(globals: SdGlobalOpts, op: string | undefined, opts: BlackboxOptions): StructuredResult {
  const dir = resolveBlackboxDir(globals);
  switch (op) {
    case "show": {
      const limit = parseLimit(opts.limit);
      const records = readRecords(dir, limit);
      return new StructuredResult("blackbox", { count: records.length, records });
    }
    case "latest":
      return new StructuredResult("blackbox", { record: readLatest(dir) });
    default:
      throw new SodaError({
        sdMessage: `soda: unknown blackbox operation "${op ?? ""}".`,
        hint: "Use one of: show, latest.",
      });
  }
}

function resolveBlackboxDir(globals: SdGlobalOpts): string {
  // This diagnostic must stay read-only. Avoid buildContext so inspecting a hang
  // recorder cannot reconcile or mutate the workspace.
  const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  return blackboxDir(repoWorkspaceDir(repoRoot));
}

function parseLimit(value: string | undefined): number {
  if (value === undefined) {
    return 50;
  }
  const limit = Number.parseInt(value, 10);
  if (!Number.isInteger(limit) || String(limit) !== value || limit < 0) {
    throw new SodaError({
      sdMessage: "soda: blackbox --limit must be a non-negative integer.",
      hint: "Use --limit 50, or omit it for the default.",
    });
  }
  return limit;
}
