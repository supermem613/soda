import fs from "node:fs";
import path from "node:path";
import { readLatest, readRecords } from "../blackbox/log.js";
import { blackboxDir } from "../blackbox/paths.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { formatErrorJson, formatStructured } from "../formatters/index.js";
import { productionHost } from "../platform/host.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import type { BlackboxRecord } from "../blackbox/types.js";
import { readArchive, writeArchive, type DpkEntry } from "../pack/zip.js";

interface BlackboxOptions {
  limit?: string;
  worktree?: string;
  stream?: string;
  sidequest?: string;
  command?: string;
  eventId?: string;
  since?: string;
  status?: "ok" | "error";
  output?: string;
  from?: string;
}

export function registerBlackbox(globals: SdGlobalOpts) {
  return async (op: string | undefined, opts: BlackboxOptions) => {
    const io = globals.host ?? productionHost;
    try {
      const rs = await runBlackbox(globals, op, opts);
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

export async function runBlackbox(globals: SdGlobalOpts, op: string | undefined, opts: BlackboxOptions): Promise<StructuredResult> {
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
    case "export":
      return new StructuredResult("blackbox", await exportBlackbox(dir, opts));
    case "import":
      return new StructuredResult("blackbox", await importBlackbox(dir, opts));
    default:
      throw new SodaError({
        sdMessage: `soda: unknown blackbox operation "${op ?? ""}".`,
        hint: "Use one of: show, query, export, import, latest.",
      });
  }

  async function exportBlackbox(dir: string, opts: BlackboxOptions): Promise<{ file: string; segments: number; records: number }> {
    if (!opts.output) {
      throw new SodaError({ sdMessage: "soda: blackbox export requires --output <file>." });
    }
    const segments = listBlackboxSegments(dir);
    const manifest = {
      kind: "soda-blackbox-export",
      version: 1,
      exportedAt: new Date().toISOString(),
      segments: segments.map((segment) => ({ name: segment.name, bytes: fs.statSync(segment.path).size })),
      records: readRecords(dir).length,
    };
    const entries: DpkEntry[] = [
      { name: "manifest.json", data: Buffer.from(JSON.stringify(manifest, null, 2) + "\n", "utf8") },
      ...segments.map((segment): DpkEntry => ({ name: `segments/${segment.name}`, sourcePath: segment.path })),
    ];
    await writeArchive(path.resolve(opts.output), entries);
    return { file: path.resolve(opts.output), segments: segments.length, records: manifest.records };
  }

  async function importBlackbox(dir: string, opts: BlackboxOptions): Promise<{ importedDir: string; segments: number }> {
    if (!opts.from) {
      throw new SodaError({ sdMessage: "soda: blackbox import requires --from <file>." });
    }
    const archive = await readArchive(path.resolve(opts.from));
    const manifest = archive.get("manifest.json");
    if (!manifest) {
      throw new SodaError({ sdMessage: "soda: blackbox import archive is missing manifest.json." });
    }
    const importedDir = path.join(dir, "imports", `import-${Date.now()}`);
    fs.mkdirSync(importedDir, { recursive: true });
    let segments = 0;
    for (const [name, data] of archive) {
      if (!name.startsWith("segments/") || !name.endsWith(".ndjson")) {
        continue;
      }
      const fileName = path.basename(name);
      fs.writeFileSync(path.join(importedDir, fileName), data);
      segments += 1;
    }
    return { importedDir, segments };
  }

  function listBlackboxSegments(dir: string): Array<{ name: string; path: string }> {
    try {
      return fs.readdirSync(dir)
        .filter((name) => name.endsWith(".ndjson"))
        .sort()
        .map((name) => ({ name, path: path.join(dir, name) }))
        .filter((segment) => fs.statSync(segment.path).isFile());
    } catch {
      return [];
    }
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
    if (opts.stream && !event.some((record) => record.type !== "sentinel" && record.recovery?.stream === opts.stream)) {
      return false;
    }
    if (opts.sidequest && !event.some((record) => record.type !== "sentinel" && record.recovery?.sidequest === opts.sidequest)) {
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
