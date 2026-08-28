import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { formatErrorJson, formatStructured } from "../formatters/index.js";
import type { JournalBeginRecord, JournalEndRecord, JournalRecord } from "../journal/types.js";
import { readRecords } from "../journal/log.js";
import { journalDir } from "../journal/paths.js";
import { readUndoHistory } from "../journal/undo.js";
import { productionHost } from "../platform/host.js";
import { assertInitialized } from "../runtime.js";
import { readArchive, writeArchive, type DpkEntry } from "../pack/zip.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import { invocationWorkingDir, resolveFilesystemArtifactPath } from "./pathPolicy.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeBoolean } from "../domain/runtime-type.js";

interface JournalOptions {
  limit?: string;
  since?: string;
  command?: string;
  status?: "ok" | "error";
  output?: string;
  from?: string;
}

type JournalOperation = {
  eventId: string;
  command: string;
  argv: string[];
  worktree: string | null;
  status: "ok" | "error" | null;
  recordedAt: string;
  startedAt: string | null;
  endedAt: string | null;
  exitCode: number | null;
  durationMs: number | null;
  errorMessage?: string;
  error?: JournalEndRecord["error"];
  recovery?: JournalBeginRecord["recovery"] | JournalEndRecord["recovery"];
  lifecycleHooks?: JournalEndRecord["lifecycleHooks"];
  undoable: boolean;
  undoReason?: string;
  redoable: boolean;
  detail?: JsonObject;
  published?: boolean;
};

type JournalOperationGroup = {
  begin?: JournalBeginRecord;
  end?: JournalEndRecord;
  sentinel?: JournalRecord & { type: "sentinel" };
};

export function registerJournal(globals: SdGlobalOpts) {
  return async (op: string | undefined, opts: JournalOptions) => {
    const io = globals.host ?? productionHost;
    try {
      // journal uses a bespoke runner rather than runCommand, so it must apply
      // the initialization gate itself. Only `sd status` is exempt.
      assertInitialized(globals);
      const rs = await runJournal(globals, op, opts);
      io.out(formatStructured(rs));
    } catch (err) {
      if (err instanceof SodaError) {
        io.out(formatErrorJson("journal", err));
        io.exit(err.exitCode);
      }
      const msg = err instanceof Error ? err.message : String(err);
      io.err(`soda: internal error: ${msg}\n`);
      io.exit(2);
    }
  };
}

export async function runJournal(globals: SdGlobalOpts, op: string | undefined, opts: JournalOptions): Promise<StructuredResult> {
  const workspaceDir = resolveWorkspaceDir(globals);
  const journalRoot = journalDir(workspaceDir);
  const workingDir = invocationWorkingDir(globals);
  const selection = op ?? "list";
  switch (selection) {
    case "list":
      return new StructuredResult("journal", listJournalOperations(journalRoot, opts));
    case "undoable":
      return new StructuredResult("journal", listUndoableOperations(journalRoot, opts));
    case "redoable":
      return new StructuredResult("journal", listRedoableOperations(journalRoot, workspaceDir, opts));
    case "export":
      return new StructuredResult("journal", await exportJournal(journalRoot, opts, workingDir));
    case "import":
      return new StructuredResult("journal", await importJournal(journalRoot, opts, workingDir));
    default:
      return new StructuredResult("journal", detailJournalOperation(journalRoot, selection));
  }
}

type ListJournalOperationsResultContract = { count: number; operations: JournalOperation[] };
function listJournalOperations(journalRoot: string, opts: JournalOptions): ListJournalOperationsResultContract {
  const operations = buildOperationsFromRecords(journalRoot);
  const filtered = applyFilters(operations, opts);
  return {
    count: filtered.length,
    operations: filtered,
  };
}

type ListUndoableOperationsResultContract = { count: number; operations: JournalOperation[] };
function listUndoableOperations(journalRoot: string, opts: JournalOptions): ListUndoableOperationsResultContract {
  const operations = buildOperationsFromRecords(journalRoot).filter((operation) => operation.undoable);
  const filtered = applyFilters(operations, opts);
  return {
    count: filtered.length,
    operations: filtered,
  };
}

type ListRedoableOperationsResultContract = { count: number; operations: JournalOperation[] };
function listRedoableOperations(journalRoot: string, workspaceDir: string, opts: JournalOptions): ListRedoableOperationsResultContract {
  const history = readUndoHistory(workspaceDir);
  const operations = buildOperationsFromRecords(journalRoot);
  const byEventId = new Map(operations.map((operation) => [operation.eventId, operation]));
  const redoable = history.redo
    .map((entry) => {
      const operation = byEventId.get(entry.eventId);
      return {
        ...(operation ?? {
          eventId: entry.eventId,
          command: entry.command,
          argv: entry.argv,
          worktree: entry.worktree,
          status: entry.status,
          recordedAt: entry.recordedAt,
          startedAt: null,
          endedAt: null,
          exitCode: null,
          durationMs: null,
          undoable: false,
          redoable: true,
        }),
        redoable: true,
        recordedAt: entry.recordedAt,
      } satisfies JournalOperation;
    });
  const filtered = applyFilters(redoable, opts);
  return {
    count: filtered.length,
    operations: filtered,
  };
}

type DetailJournalOperationResultContract = { eventId: string; operation: JournalOperation | null };
function detailJournalOperation(journalRoot: string, eventId: string): DetailJournalOperationResultContract {
  const operations = buildOperationsFromRecords(journalRoot);
  const operation = operations.find((entry) => entry.eventId === eventId) ?? null;
  return { eventId, operation };
}

function buildOperationsFromRecords(journalRoot: string): JournalOperation[] {
  const records = readRecords(journalRoot);
  const groups = new Map<string, JournalOperationGroup>();
  for (const record of records) {
    const group = groups.get(record.eventId) ?? {};
    if (record.type === "begin") {
      group.begin = record;
    } else if (record.type === "end") {
      group.end = record;
    } else if (record.type === "sentinel") {
      group.sentinel = record;
    }
    groups.set(record.eventId, group);
  }
  const operations = Array.from(groups.entries()).map(([, group]) => toOperation(group));
  return operations.filter((operation): operation is JournalOperation => operation !== null);
}

function toOperation(group: JournalOperationGroup): JournalOperation | null {
  const begin = group.begin;
  const end = group.end;
  const sentinel = group.sentinel;
  if (!begin && !end && !sentinel) {
    return null;
  }
  const command = begin?.command ?? sentinel?.command ?? "";
  const argv = begin?.argv ?? sentinel?.argv ?? [];
  const worktree = begin?.worktree ?? null;
  const status = end?.status ?? null;
  const recordedAt = end?.ts ?? begin?.ts ?? sentinel?.ts ?? new Date(0).toISOString();
  // The begin record only says an undo capture was STARTED. finishUndoCapture
  // decides after the command runs whether an entry actually entered the undo
  // history, and runtime writes that outcome onto the end record. Reporting the
  // begin flag makes `sd journal undoable` list operations `sd undo` will
  // reject, and hides the finish-time reason. The end record is authoritative
  // whenever it exists; a crashed operation has none, so its begin flag is all
  // that survives.
  const undoMeta = end?.undo ?? begin?.undo;
  const undoable = undoMeta?.eligible === true;
  const undoReason = undoMeta?.reason;
  const detail = parseOutputPreviewDetail(end?.outputPreview);
  return {
    eventId: begin?.eventId ?? end?.eventId ?? sentinel?.eventId ?? "",
    command,
    argv,
    worktree,
    status,
    recordedAt,
    startedAt: begin?.ts ?? null,
    endedAt: end?.ts ?? null,
    exitCode: end?.exitCode ?? null,
    durationMs: end?.durationMs ?? null,
    errorMessage: end?.errorMessage,
    error: end?.error,
    recovery: end?.recovery ?? begin?.recovery,
    lifecycleHooks: end?.lifecycleHooks,
    undoable,
    undoReason,
    redoable: false,
    detail,
    published: isRuntimeBoolean(detail?.published) ? detail.published : undefined,
  };
}

function parseOutputPreviewDetail(outputPreview: string | undefined): JsonObject | undefined {
  if (!outputPreview) {
    return undefined;
  }
  try {
    const parsed = JSON.parse(outputPreview);
    if (!isObjectOrNull(parsed) || parsed === null) {
      return undefined;
    }
    type AssertionContract = { data?: unknown };
const payload = /* SAFETY: asserted as AssertionContract. */ parsed as AssertionContract;
    if (Array.isArray(payload.data) && payload.data.length > 0) {
      const item = payload.data[0];
      if (item && isObjectOrNull(item) && !Array.isArray(item)) {
        return /* SAFETY: asserted as JsonObject. */ item as JsonObject;
      }
    }
    if (payload.data && isObjectOrNull(payload.data) && !Array.isArray(payload.data)) {
      return /* SAFETY: asserted as JsonObject. */ payload.data as JsonObject;
    }
    return /* SAFETY: asserted as JsonObject. */ parsed as JsonObject;
  } catch (err) {
    if (!(err instanceof SyntaxError)) {
      throw err;
    }
    return undefined;
  }
}

function applyFilters(operations: JournalOperation[], opts: JournalOptions): JournalOperation[] {
  const limit = parseLimit(opts.limit);
  const since = parseSince(opts.since);
  const status = opts.status;
  const command = opts.command;
  return operations.filter((operation) => {
    if (command && operation.command !== command) {
      return false;
    }
    if (status && operation.status !== status) {
      return false;
    }
    if (since !== null && Date.parse(operation.recordedAt) < since) {
      return false;
    }
    return true;
  }).slice(0, limit);
}

function parseLimit(value: string | undefined): number {
  if (value === undefined) {
    return 50;
  }
  const limit = Number.parseInt(value, 10);
  if (!Number.isInteger(limit) || String(limit) !== value || limit < 0) {
    throw new SodaError({
      sdMessage: "soda: journal -m must be a non-negative integer.",
      hint: "Use -m 50, or omit it for the default.",
    });
  }
  return limit;
}

function parseSince(value: string | undefined): number | null {
  if (value === undefined) {
    return null;
  }
  const since = Date.parse(value);
  if (Number.isNaN(since)) {
    throw new SodaError({ sdMessage: "soda: journal -s must be an ISO timestamp." });
  }
  return since;
}

async function exportJournal(journalRoot: string, opts: JournalOptions, workingDir: string): Promise<{ file: string; entries: number; records: number }> {
  if (!opts.output) {
    throw new SodaError({ sdMessage: "soda: journal export requires -o <file>." });
  }
  const file = resolveFilesystemArtifactPath(workingDir, opts.output);
  const entries = collectJournalEntries(journalRoot);
  const manifest = {
    kind: "soda-journal-export",
    version: 1,
    exportedAt: new Date().toISOString(),
    entries: entries.map((entry) => ({ name: entry.rel, bytes: fs.statSync(entry.abs).size })),
  };
  const archiveEntries: DpkEntry[] = [
    { name: "manifest.json", data: Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`, "utf8") },
    ...entries.map((entry) => ({ name: entry.rel, sourcePath: entry.abs })),
  ];
  fs.mkdirSync(path.dirname(file), { recursive: true });
  await writeArchive(file, archiveEntries);
  return { file, entries: archiveEntries.length, records: readRecords(journalRoot).length };
}

async function importJournal(journalRoot: string, opts: JournalOptions, workingDir: string): Promise<{ importedDir: string; entries: number; records: number }> {
  if (!opts.from) {
    throw new SodaError({ sdMessage: "soda: journal import requires -i <file>." });
  }
  const archive = await readArchive(resolveFilesystemArtifactPath(workingDir, opts.from));
  const manifest = archive.get("manifest.json");
  if (!manifest) {
    throw new SodaError({ sdMessage: "soda: journal import archive is missing manifest.json." });
  }
  fs.mkdirSync(journalRoot, { recursive: true });
  let entries = 0;
  for (const [name, data] of archive) {
    if (name === "manifest.json") {
      continue;
    }
    const absolutePath = path.join(journalRoot, name);
    fs.mkdirSync(path.dirname(absolutePath), { recursive: true });
    fs.writeFileSync(absolutePath, data);
    entries += 1;
  }
  return { importedDir: journalRoot, entries, records: readRecords(journalRoot).length };
}

function collectJournalEntries(root: string): Array<{ rel: string; abs: string }> {
  const out: Array<{ rel: string; abs: string }> = [];
  const walk = (dir: string, prefix: string): void => {
    if (!fs.existsSync(dir)) {
      return;
    }
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name;
      const abs = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(abs, rel);
      } else if (entry.isFile()) {
        out.push({ rel, abs });
      }
    }
  };
  walk(root, "");
  return out.sort((a, b) => a.rel.localeCompare(b.rel));
}

function resolveWorkspaceDir(globals: SdGlobalOpts): string {
  const cwd = globals.workingDir ?? process.cwd();
  try {
    return repoWorkspaceDir(findRepoRoot(cwd));
  } catch {
    return cwd;
  }
}
