import { readLatest, readRecords } from "../blackbox/log.js";
import { blackboxDir } from "../blackbox/paths.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { formatErrorJson, formatStructured } from "../formatters/index.js";
import { productionHost } from "../platform/host.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import type { BlackboxRecord } from "../blackbox/types.js";

interface BlackboxOptions {
  limit?: string;
  worktree?: string;
  stream?: string;
  sidequest?: string;
  command?: string;
  eventId?: string;
  since?: string;
  status?: "ok" | "error";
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
    case "query": {
      const limit = parseLimit(opts.limit);
      const records = filterEvents(readRecords(dir), opts).slice(0, limit);
      return new StructuredResult("blackbox", { count: records.length, records });
    }
    case "latest":
      return new StructuredResult("blackbox", { record: readLatest(dir) });
    default:
      throw new SodaError({
        sdMessage: `soda: unknown blackbox operation "${op ?? ""}".`,
        hint: "Use one of: show, query, latest.",
      });
  }

  function filterEvents(records: BlackboxRecord[], opts: BlackboxOptions): BlackboxRecord[] {
    const byEvent = new Map<string, BlackboxRecord[]>();
    for (const record of records) {
      const group = byEvent.get(record.eventId) ?? [];
      group.push(record);
      byEvent.set(record.eventId, group);
    }
    const out: BlackboxRecord[] = [];
    for (const record of records) {
      const event = byEvent.get(record.eventId) ?? [record];
      if (eventMatches(event, opts)) {
        out.push(record);
      }
    }
    return out;
  }

  function eventMatches(event: BlackboxRecord[], opts: BlackboxOptions): boolean {
    if (opts.eventId && !event.some((record) => record.eventId === opts.eventId)) {
      return false;
    }
    if (opts.command && !event.some((record) => record.type === "begin" && record.command === opts.command)) {
      return false;
    }
    if (opts.worktree && !event.some((record) => record.type === "begin" && record.worktree === opts.worktree)) {
      return false;
    }
    if (opts.stream && !event.some((record) => record.recovery?.stream === opts.stream)) {
      return false;
    }
    if (opts.sidequest && !event.some((record) => record.recovery?.sidequest === opts.sidequest)) {
      return false;
    }
    if (opts.status && !event.some((record) => record.type === "end" && record.status === opts.status)) {
      return false;
    }
    if (opts.since) {
      const since = Date.parse(opts.since);
      if (Number.isNaN(since)) {
        throw new SodaError({ sdMessage: "soda: blackbox --since must be an ISO timestamp." });
      }
      if (!event.some((record) => Date.parse(record.ts) >= since)) {
        return false;
      }
    }
    return true;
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
