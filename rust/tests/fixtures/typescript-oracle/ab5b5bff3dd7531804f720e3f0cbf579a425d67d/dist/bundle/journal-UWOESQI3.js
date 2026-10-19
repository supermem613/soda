import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  readArchive,
  writeArchive
} from "./chunk-QCC7B5UR.js";
import {
  invocationWorkingDir,
  resolveFilesystemArtifactPath
} from "./chunk-ANZCHQB5.js";
import {
  assertInitialized,
  readRecords,
  readUndoHistory
} from "./chunk-IPXSZ7BA.js";
import {
  journalDir
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  findRepoRoot,
  repoWorkspaceDir
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  StructuredResult,
  formatErrorJson,
  formatStructured
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeBoolean
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/journal.ts
import path from "node:path";
function registerJournal(globals) {
  return async (op, opts) => {
    const io = globals.host ?? productionHost;
    try {
      assertInitialized(globals);
      const rs = await runJournal(globals, op, opts);
      io.out(formatStructured(rs));
    } catch (err) {
      if (err instanceof SodaError) {
        io.out(formatErrorJson("journal", err));
        io.exit(err.exitCode);
      }
      const msg = err instanceof Error ? err.message : String(err);
      io.err(`soda: internal error: ${msg}
`);
      io.exit(2);
    }
  };
}
async function runJournal(globals, op, opts) {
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
function listJournalOperations(journalRoot, opts) {
  const operations = buildOperationsFromRecords(journalRoot);
  const filtered = applyFilters(operations, opts);
  return {
    count: filtered.length,
    operations: filtered
  };
}
function listUndoableOperations(journalRoot, opts) {
  const operations = buildOperationsFromRecords(journalRoot).filter((operation) => operation.undoable);
  const filtered = applyFilters(operations, opts);
  return {
    count: filtered.length,
    operations: filtered
  };
}
function listRedoableOperations(journalRoot, workspaceDir, opts) {
  const history = readUndoHistory(workspaceDir);
  const operations = buildOperationsFromRecords(journalRoot);
  const byEventId = new Map(operations.map((operation) => [operation.eventId, operation]));
  const redoable = history.redo.map((entry) => {
    const operation = byEventId.get(entry.eventId);
    return {
      ...operation ?? {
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
        redoable: true
      },
      redoable: true,
      recordedAt: entry.recordedAt
    };
  });
  const filtered = applyFilters(redoable, opts);
  return {
    count: filtered.length,
    operations: filtered
  };
}
function detailJournalOperation(journalRoot, eventId) {
  const operations = buildOperationsFromRecords(journalRoot);
  const operation = operations.find((entry) => entry.eventId === eventId) ?? null;
  return { eventId, operation };
}
function buildOperationsFromRecords(journalRoot) {
  const records = readRecords(journalRoot);
  const groups = /* @__PURE__ */ new Map();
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
  return operations.filter((operation) => operation !== null);
}
function toOperation(group) {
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
  const recordedAt = end?.ts ?? begin?.ts ?? sentinel?.ts ?? (/* @__PURE__ */ new Date(0)).toISOString();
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
    published: isRuntimeBoolean(detail?.published) ? detail.published : void 0
  };
}
function parseOutputPreviewDetail(outputPreview) {
  if (!outputPreview) {
    return void 0;
  }
  try {
    const parsed = JSON.parse(outputPreview);
    if (!isObjectOrNull(parsed) || parsed === null) {
      return void 0;
    }
    const payload = (
      /* SAFETY: asserted as AssertionContract. */
      parsed
    );
    if (Array.isArray(payload.data) && payload.data.length > 0) {
      const item = payload.data[0];
      if (item && isObjectOrNull(item) && !Array.isArray(item)) {
        return (
          /* SAFETY: asserted as JsonObject. */
          item
        );
      }
    }
    if (payload.data && isObjectOrNull(payload.data) && !Array.isArray(payload.data)) {
      return (
        /* SAFETY: asserted as JsonObject. */
        payload.data
      );
    }
    return (
      /* SAFETY: asserted as JsonObject. */
      parsed
    );
  } catch (err) {
    if (!(err instanceof SyntaxError)) {
      throw err;
    }
    return void 0;
  }
}
function applyFilters(operations, opts) {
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
function parseLimit(value) {
  if (value === void 0) {
    return 50;
  }
  const limit = Number.parseInt(value, 10);
  if (!Number.isInteger(limit) || String(limit) !== value || limit < 0) {
    throw new SodaError({
      sdMessage: "soda: journal -m must be a non-negative integer.",
      hint: "Use -m 50, or omit it for the default."
    });
  }
  return limit;
}
function parseSince(value) {
  if (value === void 0) {
    return null;
  }
  const since = Date.parse(value);
  if (Number.isNaN(since)) {
    throw new SodaError({ sdMessage: "soda: journal -s must be an ISO timestamp." });
  }
  return since;
}
async function exportJournal(journalRoot, opts, workingDir) {
  if (!opts.output) {
    throw new SodaError({ sdMessage: "soda: journal export requires -o <file>." });
  }
  const file = resolveFilesystemArtifactPath(workingDir, opts.output);
  const entries = collectJournalEntries(journalRoot);
  const manifest = {
    kind: "soda-journal-export",
    version: 1,
    exportedAt: (/* @__PURE__ */ new Date()).toISOString(),
    entries: entries.map((entry) => ({ name: entry.rel, bytes: fs.statSync(entry.abs).size }))
  };
  const archiveEntries = [
    { name: "manifest.json", data: Buffer.from(`${JSON.stringify(manifest, null, 2)}
`, "utf8") },
    ...entries.map((entry) => ({ name: entry.rel, sourcePath: entry.abs }))
  ];
  fs.mkdirSync(path.dirname(file), { recursive: true });
  await writeArchive(file, archiveEntries);
  return { file, entries: archiveEntries.length, records: readRecords(journalRoot).length };
}
async function importJournal(journalRoot, opts, workingDir) {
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
function collectJournalEntries(root) {
  const out = [];
  const walk = (dir, prefix) => {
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
function resolveWorkspaceDir(globals) {
  const cwd = globals.workingDir ?? process.cwd();
  try {
    return repoWorkspaceDir(findRepoRoot(cwd));
  } catch {
    return cwd;
  }
}
export {
  registerJournal,
  runJournal
};
