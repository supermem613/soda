import path from "node:path";
import { classifyCliDispatch, loadCliRoute } from "./dispatch.js";
import { ExitSignal, type PlatformHost } from "../platform/host.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { maybeWriteJournalSentinel } from "../runtime.js";
import {
  createPerfSink,
  runWithExclusiveProcessPerf,
  runWithPerf,
  type PerfRecorder,
} from "../platform/perf.js";
import { readPerfToggle } from "../dev/perfToggle.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import { profileDir } from "../config/paths.js";
import { SodaError } from "../errors.js";
import { formatRawError } from "../formatters/index.js";
import { installGritsGitBackend, type GritsGit } from "../grits/backend.js";
import { loadConfiguredGrits } from "../grits/loader.js";
import { setGitSpawnWarn } from "../platform/proc.js";

/**
 * In-process entry that never calls process.exit so a test harness can run many
 * commands in one process and capture output. `overrides` lets an in-process
 * caller pin globals that have no CLI flag, e.g. workingDir, so the command
 * acts on a chosen directory without mutating process.cwd().
 */
function deriveCommandName(argv: readonly string[]): string | null {
  for (const token of argv) {
    if (token === "--") {
      break;
    }
    if (!token.startsWith("-")) {
      return token;
    }
  }
  return null;
}

function tryFindRepoRoot(start: string): string | undefined {
  try {
    return findRepoRoot(start);
  } catch {
    return undefined;
  }
}

function resolvePerfEnabled(globals: SdGlobalOpts, repoRoot: string | undefined): boolean {
  if (globals.perfEnabled === true) {
    return true;
  }
  return repoRoot ? readPerfToggle(repoRoot) : false;
}

function resolvePerfReportPath(
  globals: SdGlobalOpts,
  command: string | null,
  repoRoot: string | undefined,
  homeDir: string,
): string {
  const baseDir = repoRoot
    ? path.join(repoWorkspaceDir(repoRoot), "perf")
    : path.join(profileDir(homeDir), "perf");
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const cmd = command ?? "sd";
  const eventId = globals.journalEventId ?? "noevent";
  return path.join(baseDir, `${stamp}-${cmd}-${eventId}.json`);
}

export interface RunCliExecutionOptions {
  exclusiveProcess?: boolean;
}

export async function runCli(
  argv: string[],
  host: PlatformHost,
  overrides: Partial<SdGlobalOpts> = {},
  execution: RunCliExecutionOptions = {},
): Promise<number> {
  try {
    const dispatch = classifyCliDispatch(argv);
    const globals = { ...dispatch.globals, ...overrides, host };
    const command = deriveCommandName(argv);
    let uninstallGrits: (() => void) | undefined;
    if (command !== "config") {
      const gritsModule = await loadConfiguredGrits({ homeDir: host.homeDir() });
      if (gritsModule !== null) {
        globals.gritsModule = gritsModule;
        // SAFETY: loadConfiguredGrits imported the published grits module; git is its PAL object.
        const gritsGit = gritsModule.git as GritsGit;
        uninstallGrits = installGritsGitBackend(
          gritsGit,
          (line) => host.err(line),
          gritsModule.resolvedUrl,
        );
        setGitSpawnWarn((line) => host.err(line));
      }
    }

    try {
      const workingDir = globals.workingDir ?? process.cwd();
    const repoRoot = tryFindRepoRoot(workingDir);
    let recorder: PerfRecorder | undefined;
    if (resolvePerfEnabled(globals, repoRoot)) {
      recorder = createPerfSink({ enabled: true });
      if (recorder) {
        globals.perf = recorder;
      }
    }

    const runDispatch = async (): Promise<void> => {
      if (dispatch.kind === "route") {
        const { runCliRoute } = await loadCliRoute(dispatch.route);
        await runCliRoute(globals, dispatch.remaining);
      } else {
        const { runMainCli } = await import("../cli-main.js");
        await runMainCli(globals, dispatch.remaining);
      }
    };

    const runCommand = (): Promise<void> => {
      if (recorder) {
        return runWithPerf(recorder, runDispatch);
      }
      return runDispatch();
    };
    const runExecution = (): Promise<void> | void => {
      if (execution.exclusiveProcess) {
        return runWithExclusiveProcessPerf(recorder, runCommand);
      }
      return runCommand();
    };

    if (recorder) {
      try {
        await runExecution();
      } finally {
        // Forensic side effect only. A failed report write must never change
        // the command's exit status or surface an error to the user.
        try {
          const reportPath = resolvePerfReportPath(globals, command, repoRoot, host.homeDir());
          const written = recorder.writeReport(reportPath);
          if (written) {
            host.err(`perf report: ${written}\n`);
          }
        } catch {
          /* never break the command over a perf report */
        }
      }
    } else {
      await runExecution();
    }

    maybeWriteJournalSentinel(command, globals, host);
    return host.exitCode();
    } finally {
      uninstallGrits?.();
      setGitSpawnWarn(null);
    }
  } catch (err) {
    if (err instanceof ExitSignal) {
      return err.code;
    }
    if (err instanceof SodaError) {
      const command = deriveCommandName(argv) ?? "sd";
      host.out(formatRawError(command, err.sdMessage, err.hint ?? "Run 'sd help' for usage.", { schema: `sd schema ${command}` }));
      return err.exitCode;
    }
    throw err;
  }
}
