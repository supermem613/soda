import path from "node:path";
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

interface ReportCommandOptions {
  event?: string;
  lastError?: boolean;
  output?: string;
}

interface BundledJournalEntry {
  name: string;
  abs: string;
  bytes: number;
}

interface ReportLastErrorManifest {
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

function readReportOptionsFromArgv(): ReportCommandOptions {
  const reportIndex = process.argv.findIndex((arg) => arg === "report");
  if (reportIndex < 0) {
    return {};
  }

  const argv = process.argv.slice(reportIndex + 1);
  const parsed: ReportCommandOptions = {};
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--event") {
      const value = argv[index + 1];
      if (value && !value.startsWith("-")) {
        parsed.event = value;
        index += 1;
      }
    } else if (arg.startsWith("--event=")) {
      parsed.event = arg.slice("--event=".length);
    } else if (arg === "--last-error") {
      parsed.lastError = true;
    } else if (arg === "-o" || arg === "--output") {
      const value = argv[index + 1];
      if (value && !value.startsWith("-")) {
        parsed.output = value;
        index += 1;
      }
    } else if (arg.startsWith("--output=")) {
      parsed.output = arg.slice("--output=".length);
    }
  }

  return parsed;
}

function normalizeReportOptions(op: unknown, opts: ReportCommandOptions | unknown): ReportCommandOptions {
  const readFromCommand = (candidate: unknown): ReportCommandOptions | undefined => {
    if (!candidate || typeof candidate !== "object" || Array.isArray(candidate)) {
      return undefined;
    }

    const record = candidate as Record<string, unknown> & { opts?: () => Record<string, unknown> };
    if (typeof record.opts !== "function") {
      return undefined;
    }

    const commandOptions = record.opts();
    if (!commandOptions || typeof commandOptions !== "object" || Array.isArray(commandOptions)) {
      return undefined;
    }

    return commandOptions as ReportCommandOptions;
  };

  const commandOptions = readFromCommand(opts) ?? readFromCommand(op);
  if (commandOptions) {
    return {
      event: typeof commandOptions.event === "string" ? commandOptions.event : undefined,
      lastError: commandOptions.lastError === true,
      output: typeof commandOptions.output === "string" ? commandOptions.output : undefined,
    };
  }

  const candidate = opts && typeof opts === "object" && !Array.isArray(opts) ? opts : op;
  if (!candidate || typeof candidate !== "object" || Array.isArray(candidate)) {
    return readReportOptionsFromArgv();
  }

  const record = candidate as Record<string, unknown>;
  const directOptions = {
    event: typeof record.event === "string" ? record.event : undefined,
    lastError: record.lastError === true,
    output: typeof record.output === "string" ? record.output : undefined,
  };

  if (directOptions.event || directOptions.lastError || directOptions.output) {
    return directOptions;
  }

  return readReportOptionsFromArgv();
}

function decodeArchiveEntryText(data?: Buffer): string {
  if (!data) {
    throw new SodaError({ sdMessage: "report inspect archive entry is invalid" });
  }
  return data.toString("utf8");
}

function readArchiveManifest(archive: unknown): Record<string, unknown> {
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

  let manifest: unknown;
  try {
    manifest = JSON.parse(manifestText);
  } catch {
    throw new SodaError({ sdMessage: "report inspect manifest.json is invalid" });
  }

  if (!manifest || typeof manifest !== "object" || Array.isArray(manifest)) {
    throw new SodaError({ sdMessage: "report inspect manifest.json is invalid" });
  }

  const manifestRecord = manifest as Record<string, unknown>;
  if (typeof manifestRecord.kind !== "string" || typeof manifestRecord.version !== "number" || typeof manifestRecord.command !== "string") {
    throw new SodaError({ sdMessage: "report inspect manifest.json is invalid" });
  }

  return manifestRecord;
}

function hasErrorJournalRecord(journalRoot: string): boolean {
  return readRecords(journalRoot).some((record) => record.type === "end" && record.status === "error");
}

function deriveLastErrorFromJournal(journalRoot: string): ReportLastErrorManifest | undefined {
  const records = readRecords(journalRoot);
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
    exitCode: typeof errorEndRecord.exitCode === "number" ? errorEndRecord.exitCode : 1,
    errorMessage: normalizedErrorMessage,
    recordedAt: beginRecord?.ts,
    endedAt: errorEndRecord.ts,
    durationMs: typeof errorEndRecord.durationMs === "number" ? errorEndRecord.durationMs : undefined,
    error: errorEndRecord.error,
  };
}

export function registerReport(globals: SdGlobalOpts) {
  return async function (op?: unknown, zip?: unknown, opts?: ReportCommandOptions | unknown) {
    const normalizedOpts = normalizeReportOptions(op, opts);
    const opValue = typeof op === "string" && op.trim().length > 0 ? op : undefined;
    const operation = opValue ?? "report";
    const invocationArgv = [
      ...(opValue ? [opValue] : []),
      ...(typeof zip === "string" && zip.trim().length > 0 ? [zip.trim()] : []),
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
        event: normalizedOpts.event,
        lastError: undefined as unknown,
        output: normalizedOpts.output,
        file: undefined as string | undefined,
        path: undefined as string | undefined,
        entries: 0,
        records: 0,
        manifest: null as unknown,
      };

      if (operation === "inspect") {
        const zipValue = typeof zip === "string" ? zip.trim() : "";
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
        const journalEntries = Array.isArray(manifest.entries) ? (manifest.entries as Array<Record<string, unknown>>) : [];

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
          journalEntrySummary: journalEntries.map((entry) => String((entry as { name?: unknown }).name ?? "")).filter(Boolean).join(", "),
          manifest,
          lastError: (manifest.lastError as unknown) ?? undefined,
        });
      }

      const outputValue = normalizedOpts.output?.trim();
      const outputPath = outputValue
        ? resolveFilesystemArtifactPath(workingDir, outputValue)
        : resolveFilesystemArtifactPath(workingDir, "report.zip");

      if (!outputPath) {
        return new StructuredResult("report", result);
      }

      const journalEntries = collectJournalEntries(journalRoot);
      const shouldCaptureLastError = normalizedOpts.lastError === true || (operation === "report" && hasErrorJournalRecord(journalRoot));
      const lastError = shouldCaptureLastError ? deriveLastErrorFromJournal(journalRoot) : undefined;
      const manifest = {
        kind: "soda-report",
        version: 1,
        command: "report",
        exportedAt: new Date().toISOString(),
        repository: repoRoot,
        worktree: wtName,
        repoRoot,
        workspaceDir,
        wtName,
        journalEventId: globals.journalEventId ?? null,
        entries: journalEntries.map((entry) => ({ name: entry.name, bytes: entry.bytes })),
        ...(lastError ? { lastError } : {}),
      };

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
        lastError: (manifest.lastError as unknown) ?? undefined,
      });
    });
  };
}

function collectJournalEntries(root: string): BundledJournalEntry[] {
  const out: BundledJournalEntry[] = [];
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
        out.push({ name: `journal/${rel.split(path.sep).join("/")}`, abs, bytes: fs.statSync(abs).size });
      }
    }
  };
  walk(root, "");
  return out.sort((a, b) => a.name.localeCompare(b.name));
}
