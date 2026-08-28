import path from "node:path";
import type { SdContext } from "../context.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { formatErrorJson } from "../formatters/index.js";
import { productionHost } from "../platform/host.js";
import { findRepoRoot, isWorkspaceInitialized } from "../workspace/paths.js";
import { buildDpkDiffResultSet } from "../diff/dpkTransform.js";
import { invocationWorkingDir, resolveFilesystemArtifactPath } from "./pathPolicy.js";
import { applyVdiffSourceMeta, createVdiffProviderOperations, resultSetToRecords } from "../vdiff/providerOperations.js";
import { createVdiffProviders } from "../review/providers.js";
import { ReviewController } from "../review/controller.js";
import { normalizeVdiffRecords } from "../review/normalize.js";
import { readDiffFile, readDiffJson, readStdin } from "../review/capturedInput.js";
import {
  assertHistoryDepthAliasOnly,
  assertReviewSourceSelector,
  isReviewHistoryAlias,
  resolveReviewHistoryDepth,
  resolveReviewSource,
} from "../review/source.js";
import { runTextReadCommand } from "../runtime.js";
import { renderReviewFrame, renderReviewText } from "../tdiff/frame.js";
import { assertTdiffMutationAllowed, determineTdiffMode } from "../tdiff/mode.js";
import { createTerminalKitDriver, withTerminalSession } from "../tdiff/terminal.js";
import { runInteractiveTdiff } from "../tdiff/interactive.js";
import type { VdiffRecord } from "../review/records.js";
import { handleVdiffAction } from "./vdiff.js";
import { isRuntimeString } from "../domain/runtime-type.js";

interface TdiffCommandOptions {
  c?: string;
  stream?: string;
  fromDiff?: string;
  stdin?: boolean;
  m?: string;
}

export function renderCapturedTdiff(diffPath: string): string {
  const records = normalizeVdiffRecords(readDiffFile(diffPath));
  return renderReviewText(records);
}

export function registerTdiff(globals: SdGlobalOpts) {
  return async (targetOrOptions: string | undefined | TdiffCommandOptions, maybeOptions?: TdiffCommandOptions) => {
    const host = globals.host ?? productionHost;
    const target = isRuntimeString(targetOrOptions) || targetOrOptions === undefined ? targetOrOptions : undefined;
    const options = isRuntimeString(targetOrOptions) || targetOrOptions === undefined
      ? (maybeOptions ?? {})
      : targetOrOptions;
    const historyAlias = isReviewHistoryAlias(target);

    try {
      assertReviewSourceSelector("tdiff", target, options);
      assertHistoryDepthAliasOnly("tdiff", historyAlias, options);
      const workingDir = invocationWorkingDir(globals);
      if (options.fromDiff || options.stdin) {
        const records = options.stdin
          ? readDiffJson(await readStdin(), "stdin")
          : readDiffFile(resolveFilesystemArtifactPath(workingDir, options.fromDiff ?? ""));
        await presentOffline(globals, records);
        return;
      }

      if (!historyAlias && isRuntimeString(target) && target.toLowerCase().endsWith(".dpk")) {
        const dpkPath = path.isAbsolute(target) ? target : resolveFilesystemArtifactPath(workingDir, target);
        const records = applyVdiffSourceMeta(
          resultSetToRecords(await buildDpkDiffResultSet(workingDir, dpkPath, true)),
          { kind: "dpk", id: target, dpkPath },
        );
        await presentOffline(globals, records);
        return;
      }

      await runTextReadCommand("tdiff", globals, async (ctx) => {
        const providers = liveProviders(ctx, target, options, historyAlias);
        const mode = determineTdiffMode({
          inputIsTty: Boolean(process.stdin.isTTY),
          outputIsTty: Boolean(process.stdout.isTTY),
          mutating: false,
        });
        if (mode === "interactive") {
          const controller = new ReviewController(
            providers,
            (action) => {
              assertTdiffMutationAllowed(mode);
              return handleVdiffAction(ctx, action, providers.getManifest);
            },
          );
          await runInteractiveTdiff(controller, createTerminalKitDriver(), {
            watchRoots: [ctx.repoRoot],
            repoRoot: ctx.repoRoot,
            cwd: ctx.globals.workingDir ?? ctx.repoRoot,
          });
          return undefined;
        }
        return presentTdiffRecords(await providers.getBundle(), {
          inputIsTty: false,
          outputIsTty: false,
        }, historyAlias && providers.getSources ? await providers.getSources() : []);
      });
    } catch (err) {
      handleStandaloneError(err, host);
    }
  };
}

async function presentOffline(globals: SdGlobalOpts, records: VdiffRecord[]): Promise<void> {
  if (hasInitializedWorkspace(globals.workingDir ?? process.cwd())) {
    await runTextReadCommand("tdiff", globals, () => presentTdiffRecords(records));
    return;
  }
  const text = await presentTdiffRecords(records);
  if (text !== undefined) {
    (globals.host ?? productionHost).out(text);
  }
}

function hasInitializedWorkspace(cwd: string): boolean {
  try {
    return isWorkspaceInitialized(findRepoRoot(cwd));
  } catch {
    return false;
  }
}

function liveProviders(
  ctx: SdContext,
  target: string | undefined,
  options: TdiffCommandOptions,
  historyAlias: boolean,
) {
  const resolvedSource = historyAlias ? undefined : resolveReviewSource(ctx, target, options);
  const activeDiffOptions = historyAlias
    ? { c: /* SAFETY: asserted as string | undefined. */ undefined as string | undefined, stream: /* SAFETY: asserted as string | undefined. */ undefined as string | undefined }
    : { c: resolvedSource?.c ?? options.c, stream: resolvedSource?.stream ?? options.stream };
  const committedPreviewMode = Boolean(
    options.c || resolvedSource?.kind === "commit" || resolvedSource?.kind === "changelist",
  );
  return createVdiffProviders({
    ctx,
    activeDiffOptions,
    resolvedSource,
    committedPreviewMode,
    ellipsisAlias: historyAlias,
    historyDepth: resolveReviewHistoryDepth(options),
    operations: createVdiffProviderOperations(),
  });
}

export async function presentTdiffRecords(
  records: VdiffRecord[],
  tty = { inputIsTty: Boolean(process.stdin.isTTY), outputIsTty: Boolean(process.stdout.isTTY) },
  sources: Array<{ id: string; label: string }> = [],
): Promise<string | undefined> {
  const normalized = normalizeVdiffRecords(records);
  const mode = determineTdiffMode({ ...tty, mutating: false });
  if (mode === "read-only-text") {
    return renderReviewText(normalized, sources);
  }

  const driver = createTerminalKitDriver();
  await withTerminalSession(driver, async () => {
    driver.draw(renderReviewFrame(normalized, { width: driver.width(), height: driver.height() }));
    while (await driver.nextCommand() !== "exit") {
      driver.draw(renderReviewFrame(normalized, { width: driver.width(), height: driver.height() }));
    }
  });
  return undefined;
}

function handleStandaloneError<TUnparsed>(err: TUnparsed, host: typeof productionHost): never {
  if (err instanceof SodaError) {
    host.out(formatErrorJson("tdiff", err));
    host.exit(err.exitCode);
  }
  const message = err instanceof Error ? err.message : String(err);
  host.err(`soda: internal error: ${message}\n`);
  host.exit(2);
}
