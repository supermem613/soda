import { readLatest, readRecords } from "../blackbox/log.js";
import { blackboxDir } from "../blackbox/paths.js";
import type { BlackboxRecord } from "../blackbox/types.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { formatErrorJson, formatStructured } from "../formatters/index.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";

interface BlackboxOptions {
  limit?: string;
}

export function registerBlackbox(globals: SdGlobalOpts) {
  return async (op: string | undefined, opts: BlackboxOptions) => {
    try {
      const rs = runBlackbox(globals, op, opts);
      process.stdout.write(formatStructured(rs));
    } catch (err) {
      if (err instanceof SodaError) {
        process.stdout.write(formatErrorJson("blackbox", err));
        process.exit(err.exitCode);
      }
      const msg = err instanceof Error ? err.message : String(err);
      process.stderr.write(`soda: internal error: ${msg}\n`);
      process.exit(2);
    }
  };
}

export function runBlackbox(globals: SdGlobalOpts, op: string | undefined, opts: BlackboxOptions): StructuredResult {
  const dir = resolveBlackboxDir(globals);
  switch (op) {
    case "show": {
      const limit = parseLimit(opts.limit);
      const records = readRecords(dir, limit).map(withRenderablePreview);
      return new StructuredResult("blackbox", { count: records.length, records });
    }
    case "latest": {
      const record = readLatest(dir);
      return new StructuredResult("blackbox", { record: record === null ? null : withRenderablePreview(record) });
    }
    default:
      throw new SodaError({
        sdMessage: `soda: unknown blackbox operation "${op ?? ""}".`,
        hint: "Use one of: show, latest.",
      });
  }
}

type RenderableRecord = BlackboxRecord | (BlackboxRecord & { outputPreviewJson: unknown });

const NOT_JSON = Symbol("not-json");

/**
 * Expose a captured JSON command output as structured data so renderers can show
 * a tree instead of one truncated scalar line. The raw `outputPreview` string is
 * preserved for scripts and the raw-output contract; `outputPreviewJson` is added
 * only when the preview parses as a JSON object or array.
 */
function withRenderablePreview(record: BlackboxRecord): RenderableRecord {
  if (record.type !== "end" || record.outputPreview === undefined) {
    return record;
  }
  const parsed = parseJsonPreview(record.outputPreview);
  if (parsed === NOT_JSON) {
    return record;
  }
  return { ...record, outputPreviewJson: parsed };
}

function parseJsonPreview(preview: string): unknown {
  const trimmed = preview.trim();
  if (trimmed.length === 0 || (trimmed[0] !== "{" && trimmed[0] !== "[")) {
    return NOT_JSON;
  }
  try {
    return JSON.parse(trimmed);
  } catch {
    return NOT_JSON;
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
