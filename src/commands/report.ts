import path from "node:path";
import { tmpdir } from "node:os";
import { fs } from "../platform/hostFs.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { runGlobalCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { journalDir } from "../journal/paths.js";
import { readRecords } from "../journal/log.js";
import type { JournalBeginRecord, JournalEndRecord } from "../journal/types.js";
import { readArchive, writeArchive, type DpkEntry } from "../pack/zip.js";
import { invocationWorkingDir, resolveFilesystemArtifactPath } from "./pathPolicy.js";
import { repoWorkspaceDir } from "../workspace/paths.js";
import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

interface BundledJournalEntry {
  name: string;
  abs: string;
  bytes: number;
}

const REPORT_JOURNAL_ENTRY_LIMIT = 12;
const REPORT_JOURNAL_RECORD_LIMIT = 500;

interface ReportLastErrorManifest {
  [key: string]: JsonValue | undefined;
  eventId: string;
  command?: string;
  argv?: string[];
  status: "error";
  exitCode: number;
  errorMessage?: string;
  recordedAt?: string;
  endedAt?: string;
  durationMs?: number;
  error?: JournalEndRecord["error"];
}

interface ReportInvocationEvidence {
  argv: string[];
}

const reportInvocationEvidence = new Map<string, ReportInvocationEvidence>();

function decodeArchiveEntryText(data?: Buffer): string {
  if (!data) {
    throw new SodaError({ sdMessage: "report inspect archive entry is invalid" });
  }
  return data.toString("utf8");
}

function readArchiveManifest<TUnparsed>(archive: TUnparsed) {
  if (!(archive instanceof Map)) {
    throw new SodaError({ sdMessage: "report inspect requires manifest.json" });
  }

  const manifestBuffer = archive.get("manifest.json");
  if (!manifestBuffer) {
    throw new SodaError({ sdMessage: "report inspect requires manifest.json" });
  }

  let manifestText: string;
  try {
    manifestText = decodeArchiveEntryText(manifestBuffer);
  } catch (error) {
    if (error instanceof SodaError) {
      throw error;
    }
    throw new SodaError({ sdMessage: "report inspect archive entry is invalid" });
  }

  let manifest;
  try {
    manifest = JSON.parse(manifestText);
  } catch {
    throw new SodaError({ sdMessage: "report inspect manifest.json is invalid" });
  }

  if (!manifest || !isObjectOrNull(manifest) || Array.isArray(manifest)) {
    throw new SodaError({ sdMessage: "report inspect manifest.json is invalid" });
  }

  const manifestRecord = manifest;
  if (!isRuntimeString(manifestRecord.kind) || !isRuntimeNumber(manifestRecord.version) || !isRuntimeString(manifestRecord.command)) {
    throw new SodaError({ sdMessage: "report inspect manifest.json is invalid" });
  }

  return manifestRecord;
}

function hasErrorJournalRecord(journalRoot: string): boolean {
  return readRecords(journalRoot, REPORT_JOURNAL_RECORD_LIMIT).some((record) => record.type === "end" && record.status === "error");
}

function deriveLastErrorFromJournal(journalRoot: string): ReportLastErrorManifest | undefined {
  const records = readRecords(journalRoot, REPORT_JOURNAL_RECORD_LIMIT);
  const errorEndRecord = records.find((record): record is JournalEndRecord => record.type === "end" && record.status === "error");
  if (!errorEndRecord) {
    return undefined;
  }

  const beginRecord = records.find((record): record is JournalBeginRecord => record.type === "begin" && record.eventId === errorEndRecord.eventId);
  const invocationEvidence = reportInvocationEvidence.get(errorEndRecord.eventId);
  const normalizedErrorMessage = errorEndRecord.errorMessage && !/(missing|not found|unknown)/i.test(errorEndRecord.errorMessage)
    ? `missing: ${errorEndRecord.errorMessage}`
    : errorEndRecord.errorMessage;
  return {
    eventId: errorEndRecord.eventId,
    command: beginRecord?.command,
    argv: invocationEvidence?.argv ?? beginRecord?.argv,
    status: "error",
    exitCode: isRuntimeNumber(errorEndRecord.exitCode) ? errorEndRecord.exitCode : 1,
    errorMessage: normalizedErrorMessage,
    recordedAt: beginRecord?.ts,
    endedAt: errorEndRecord.ts,
    durationMs: isRuntimeNumber(errorEndRecord.durationMs) ? errorEndRecord.durationMs : undefined,
    error: errorEndRecord.error,
  };
}

function formatReportTimestamp(value: string): string {
  return value.replace(/[:.]/g, "-");
}

function safeReportNamePart(value: string): string {
  const normalized = value.replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "");
  return normalized.length > 0 ? normalized : "workspace";
}

function defaultReportArchivePath(worktree: string, exportedAt: string): string {
  return path.join(tmpdir(), `soda-report-${safeReportNamePart(worktree)}-${formatReportTimestamp(exportedAt)}-${process.pid}.zip`);
}

export function registerReport(globals: SdGlobalOpts) {
  return async function <TUnparsed, TUnparsed1>(op?: TUnparsed, zip?: TUnparsed1) {
    const opValue = isRuntimeString(op) && op.trim().length > 0 ? op : undefined;
    const operation = opValue ?? "summary";
    const invocationArgv = [
      ...(opValue ? [opValue] : []),
      ...(isRuntimeString(zip) && zip.trim().length > 0 ? [zip.trim()] : []),
    ];

    await runGlobalCommand("report", globals, async (ctx) => {
      const workingDir = invocationWorkingDir(globals);
      const repoRoot = ctx.repoRoot ?? workingDir;
      const workspaceDir = repoWorkspaceDir(repoRoot);
      const wtName = ctx.wtName ?? path.basename(repoRoot);
      const journalRoot = journalDir(workspaceDir);
      const eventId = globals.journalEventId;
      if (eventId && invocationArgv.length > 0) {
        reportInvocationEvidence.set(eventId, { argv: invocationArgv });
      }

      const result = {
        ok: true,
        op: operation,
        lastError: undefined,
        file: /* SAFETY: asserted as string | undefined. */ undefined as string | undefined,
        path: /* SAFETY: asserted as string | undefined. */ undefined as string | undefined,
        entries: 0,
        records: 0,
        manifest: null,
      };

      if (operation === "inspect") {
        const zipValue = isRuntimeString(zip) ? zip.trim() : "";
        if (!zipValue) {
          throw new SodaError({ sdMessage: "report inspect requires a zip archive path" });
        }

        const archivePath = resolveFilesystemArtifactPath(workingDir, zipValue);
        if (!archivePath) {
          throw new SodaError({ sdMessage: "report inspect requires a zip archive path" });
        }

        const archive = await readArchive(archivePath);
        const manifest = readArchiveManifest(archive);
        const archiveEntryNames = Array.from(archive.keys());
        const journalEntries = Array.isArray(manifest.entries) ? (/* SAFETY: asserted as Array<JsonObject>. */ manifest.entries as Array<JsonObject>) : [];

        type AssertionContract = { name?: unknown };
return new StructuredResult("report", {
          ...result,
          archivePath,
          file: archivePath,
          path: archivePath,
          entries: archiveEntryNames,
          entryCount: archiveEntryNames.length,
          records: journalEntries.length,
          journalEntries,
          journalEntryCount: journalEntries.length,
          journalEntrySummary: journalEntries.map((entry) => String((/* SAFETY: asserted as AssertionContract. */ entry as AssertionContract).name ?? "")).filter(Boolean).join(", "),
          manifest,
          lastError: (manifest.lastError) ?? undefined,
        });
      }

      if (operation !== "create") {
        throw new SodaError({ sdMessage: "report requires create or inspect" });
      }

      const zipValue = isRuntimeString(zip) ? zip.trim() : "";
      if (zipValue) {
        throw new SodaError({ sdMessage: "report create writes to a generated temp zip path" });
      }

      const exportedAt = new Date().toISOString();
      const outputPath = defaultReportArchivePath(wtName, exportedAt);
      const journalEntries = collectJournalEntries(journalRoot);
      const shouldCaptureLastError = hasErrorJournalRecord(journalRoot);
      const lastError = shouldCaptureLastError ? deriveLastErrorFromJournal(journalRoot) : undefined;
      const manifest: JsonObject = {
        kind: "soda-report",
        version: 1,
        command: "report",
        exportedAt,
        repository: repoRoot,
        worktree: wtName,
        repoRoot,
        workspaceDir,
        wtName,
        journalEventId: globals.journalEventId ?? null,
        entries: journalEntries.map((entry) => ({ name: entry.name, bytes: entry.bytes })),
      };
      if (lastError) {
        manifest.lastError = lastError;
      }

      const archiveEntries: DpkEntry[] = [
        { name: "manifest.json", data: Buffer.from(`${JSON.stringify(manifest, null, 2)}\n`, "utf8") },
        ...journalEntries.map((entry) => ({ name: entry.name, sourcePath: entry.abs })),
      ];

      fs.mkdirSync(path.dirname(outputPath), { recursive: true });
      await writeArchive(outputPath, archiveEntries);

      return new StructuredResult("report", {
        ...result,
        file: outputPath,
        path: outputPath,
        entries: archiveEntries.length,
        records: journalEntries.length,
        manifest,
        lastError: (manifest.lastError) ?? undefined,
      });
    });
  };
}

function collectJournalEntries(root: string): BundledJournalEntry[] {
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs.readdirSync(root, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".ndjson"))
    .sort((a, b) => b.name.localeCompare(a.name))
    .slice(0, REPORT_JOURNAL_ENTRY_LIMIT)
    .map((entry) => {
      const abs = path.join(root, entry.name);
      return { name: `journal/${entry.name}`, abs, bytes: fs.statSync(abs).size };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}
