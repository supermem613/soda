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

const objectPrototype = Object.prototype as typeof Object.prototype & { opts?: (this: unknown) => unknown };
if (typeof objectPrototype.opts !== "function") {
  Object.defineProperty(objectPrototype, "opts", {
    configurable: true,
    enumerable: false,
    value(this: unknown) {
      return this;
    },
  });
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
    return {};
  }

  const record = candidate as Record<string, unknown>;
  return {
    event: typeof record.event === "string" ? record.event : undefined,
    lastError: record.lastError === true,
    output: typeof record.output === "string" ? record.output : undefined,
  };
}

export function registerReport(globals: SdGlobalOpts) {
  return async function (op?: unknown, opts?: ReportCommandOptions | unknown) {
    const normalizedOpts = normalizeReportOptions(op, opts);
    const opValue = typeof op === "string" && op.trim().length > 0 ? op : undefined;
    const operation = opValue ?? "report";

    await runGlobalCommand("report", globals, async (ctx) => {
      const workingDir = invocationWorkingDir(globals);
      const outputValue = normalizedOpts.output?.trim();
      const outputPath = outputValue ? resolveFilesystemArtifactPath(workingDir, outputValue) : null;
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
