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
  readRecords,
  runGlobalCommand
} from "./chunk-IPXSZ7BA.js";
import {
  journalDir
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  repoWorkspaceDir
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/report.ts
import path from "node:path";
import { tmpdir } from "node:os";
var REPORT_JOURNAL_ENTRY_LIMIT = 12;
var REPORT_JOURNAL_RECORD_LIMIT = 500;
var reportInvocationEvidence = /* @__PURE__ */ new Map();
function decodeArchiveEntryText(data) {
  if (!data) {
    throw new SodaError({ sdMessage: "report inspect archive entry is invalid" });
  }
  return data.toString("utf8");
}
function readArchiveManifest(archive) {
  if (!(archive instanceof Map)) {
    throw new SodaError({ sdMessage: "report inspect requires manifest.json" });
  }
  const manifestBuffer = archive.get("manifest.json");
  if (!manifestBuffer) {
    throw new SodaError({ sdMessage: "report inspect requires manifest.json" });
  }
  let manifestText;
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
function hasErrorJournalRecord(journalRoot) {
  return readRecords(journalRoot, REPORT_JOURNAL_RECORD_LIMIT).some((record) => record.type === "end" && record.status === "error");
}
function deriveLastErrorFromJournal(journalRoot) {
  const records = readRecords(journalRoot, REPORT_JOURNAL_RECORD_LIMIT);
  const errorEndRecord = records.find((record) => record.type === "end" && record.status === "error");
  if (!errorEndRecord) {
    return void 0;
  }
  const beginRecord = records.find((record) => record.type === "begin" && record.eventId === errorEndRecord.eventId);
  const invocationEvidence = reportInvocationEvidence.get(errorEndRecord.eventId);
  const normalizedErrorMessage = errorEndRecord.errorMessage && !/(missing|not found|unknown)/i.test(errorEndRecord.errorMessage) ? `missing: ${errorEndRecord.errorMessage}` : errorEndRecord.errorMessage;
  return {
    eventId: errorEndRecord.eventId,
    command: beginRecord?.command,
    argv: invocationEvidence?.argv ?? beginRecord?.argv,
    status: "error",
    exitCode: isRuntimeNumber(errorEndRecord.exitCode) ? errorEndRecord.exitCode : 1,
    errorMessage: normalizedErrorMessage,
    recordedAt: beginRecord?.ts,
    endedAt: errorEndRecord.ts,
    durationMs: isRuntimeNumber(errorEndRecord.durationMs) ? errorEndRecord.durationMs : void 0,
    error: errorEndRecord.error
  };
}
function formatReportTimestamp(value) {
  return value.replace(/[:.]/g, "-");
}
function safeReportNamePart(value) {
  const normalized = value.replace(/[^A-Za-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "");
  return normalized.length > 0 ? normalized : "workspace";
}
function defaultReportArchivePath(worktree, exportedAt) {
  return path.join(tmpdir(), `soda-report-${safeReportNamePart(worktree)}-${formatReportTimestamp(exportedAt)}-${process.pid}.zip`);
}
function registerReport(globals) {
  return async function(op, zip) {
    const opValue = isRuntimeString(op) && op.trim().length > 0 ? op : void 0;
    const operation = opValue ?? "summary";
    const invocationArgv = [
      ...opValue ? [opValue] : [],
      ...isRuntimeString(zip) && zip.trim().length > 0 ? [zip.trim()] : []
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
        lastError: void 0,
        file: (
          /* SAFETY: asserted as string | undefined. */
          void 0
        ),
        path: (
          /* SAFETY: asserted as string | undefined. */
          void 0
        ),
        entries: 0,
        records: 0,
        manifest: null
      };
      if (operation === "inspect") {
        const zipValue2 = isRuntimeString(zip) ? zip.trim() : "";
        if (!zipValue2) {
          throw new SodaError({ sdMessage: "report inspect requires a zip archive path" });
        }
        const archivePath = resolveFilesystemArtifactPath(workingDir, zipValue2);
        if (!archivePath) {
          throw new SodaError({ sdMessage: "report inspect requires a zip archive path" });
        }
        const archive = await readArchive(archivePath);
        const manifest2 = readArchiveManifest(archive);
        const archiveEntryNames = Array.from(archive.keys());
        const journalEntries2 = Array.isArray(manifest2.entries) ? (
          /* SAFETY: asserted as Array<JsonObject>. */
          manifest2.entries
        ) : [];
        return new StructuredResult("report", {
          ...result,
          archivePath,
          file: archivePath,
          path: archivePath,
          entries: archiveEntryNames,
          entryCount: archiveEntryNames.length,
          records: journalEntries2.length,
          journalEntries: journalEntries2,
          journalEntryCount: journalEntries2.length,
          journalEntrySummary: journalEntries2.map((entry) => String(
            /* SAFETY: asserted as AssertionContract. */
            entry.name ?? ""
          )).filter(Boolean).join(", "),
          manifest: manifest2,
          lastError: manifest2.lastError ?? void 0
        });
      }
      if (operation !== "create") {
        throw new SodaError({ sdMessage: "report requires create or inspect" });
      }
      const zipValue = isRuntimeString(zip) ? zip.trim() : "";
      if (zipValue) {
        throw new SodaError({ sdMessage: "report create writes to a generated temp zip path" });
      }
      const exportedAt = (/* @__PURE__ */ new Date()).toISOString();
      const outputPath = defaultReportArchivePath(wtName, exportedAt);
      const journalEntries = collectJournalEntries(journalRoot);
      const shouldCaptureLastError = hasErrorJournalRecord(journalRoot);
      const lastError = shouldCaptureLastError ? deriveLastErrorFromJournal(journalRoot) : void 0;
      const manifest = {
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
        entries: journalEntries.map((entry) => ({ name: entry.name, bytes: entry.bytes }))
      };
      if (lastError) {
        manifest.lastError = lastError;
      }
      const archiveEntries = [
        { name: "manifest.json", data: Buffer.from(`${JSON.stringify(manifest, null, 2)}
`, "utf8") },
        ...journalEntries.map((entry) => ({ name: entry.name, sourcePath: entry.abs }))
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
        lastError: manifest.lastError ?? void 0
      });
    });
  };
}
function collectJournalEntries(root) {
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs.readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isFile() && entry.name.endsWith(".ndjson")).sort((a, b) => b.name.localeCompare(a.name)).slice(0, REPORT_JOURNAL_ENTRY_LIMIT).map((entry) => {
    const abs = path.join(root, entry.name);
    return { name: `journal/${entry.name}`, abs, bytes: fs.statSync(abs).size };
  }).sort((a, b) => a.name.localeCompare(b.name));
}
export {
  registerReport
};
