import path from "node:path";
import { fs } from "../platform/hostFs.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { runGlobalCommand } from "../runtime.js";
import { journalDir } from "../journal/paths.js";
import { writeArchive, type DpkEntry } from "../pack/zip.js";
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

export function registerReport(globals: SdGlobalOpts) {
  return async function (op?: unknown, opts?: ReportCommandOptions | unknown) {
    const normalizedOpts = normalizeReportOptions(op, opts);
    const opValue = typeof op === "string" && op.trim().length > 0 ? op : undefined;
    const operation = opValue ?? "report";

    await runGlobalCommand("report", globals, async (ctx) => {
      const workingDir = invocationWorkingDir(globals);
      const outputValue = normalizedOpts.output?.trim();
      const outputPath = outputValue
        ? resolveFilesystemArtifactPath(workingDir, outputValue)
        : resolveFilesystemArtifactPath(workingDir, "report.zip");
      const repoRoot = ctx.repoRoot ?? workingDir;
      const workspaceDir = repoWorkspaceDir(repoRoot);
      const wtName = ctx.wtName ?? path.basename(repoRoot);
      const journalRoot = journalDir(workspaceDir);

      const result = {
        ok: true,
        op: operation,
        event: normalizedOpts.event,
        lastError: normalizedOpts.lastError === true,
        output: normalizedOpts.output,
        file: outputPath,
        path: outputPath,
        entries: 0,
        records: 0,
        manifest: null as unknown,
      };

      if (!outputPath) {
        return new StructuredResult("report", result);
      }

      const journalEntries = collectJournalEntries(journalRoot);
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
