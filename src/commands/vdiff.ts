import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, repoRelative, resolveFileArg, runDiagnosticCommand, runLiveReadCommand, toDepotPath } from "../runtime.js";
import { assertUnsubmitRecoveryAccess } from "../context.js";
import { withUnsubmitGuard } from "../workspace/carryJournal.js";
import { repoIdentity } from "../workspace/repoIdentity.js";
import { fileNotOpened, invalidPendingClName, SodaError } from "../errors.js";
import { renderVdiffHtml, type VdiffRecord } from "../vdiff/html.js";
import {
  startVdiffServer,
  type VdiffNoteResultContract,
  type VdiffServerOptions,
  type VdiffThreadsResultContract,
} from "../vdiff/server.js";
import { type PerfRecorder } from "../platform/perf.js";
import { launchVdiffWindow, type VdiffWindowLaunch } from "../vdiff/window.js";
import { parseVdiffWorkerReadiness, sendVdiffWorkerReadiness, writeVdiffWorkerReadiness, type VdiffWorkerReadyChannel, type VdiffWorkerReadiness } from "../vdiff/session.js";
import { launchDetachedVdiffWorker, terminateDetachedVdiffWorker } from "../platform/proc.js";
import { formatErrorJson, formatResult } from "../formatters/index.js";
import { DEFAULT_CL, isValidPendingClName, type ChunkAssignment, type SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";
import { resolveContentReferences } from "../diff/bundleStore.js";
import { ensureChangelist, findOpenedFile, mutatePending, normalizePath, pruneEmptyNamedChangelists } from "../workspace/pending.js";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { changeSegments, chunkSignature, dropAssignments } from "../chunks/ownership.js";
import { revertOpenedFiles } from "./revert.js";
import { submitChangelist } from "./submit.js";
import { withLock } from "../workspace/locks.js";
import { assertNoCarryJournal } from "../workspace/carryJournal.js";
import { applyResolution } from "../merge/applyResolution.js";
import { invocationWorkingDir, resolveFilesystemArtifactPath } from "./pathPolicy.js";
import { buildDpkDiffResultSet } from "../diff/dpkTransform.js";
import { readDiffFile, readDiffJson, readStdin } from "../review/capturedInput.js";
import {
  REVIEW_HISTORY_TOKEN,
  assertHistoryDepthAliasOnly as assertReviewHistoryDepthAliasOnly,
  assertReviewSourceSelector,
  isReviewHistoryAlias,
  resolveReviewHistoryDepth,
  resolveReviewSource,
} from "../review/source.js";
import { applyVdiffSourceMeta, createVdiffProviderOperations, resultSetToRecords, startPerfMilestone } from "../vdiff/providerOperations.js";
import { createVdiffProviders, type VdiffProviders } from "../review/providers.js";
import { ReviewController } from "../review/controller.js";
import {
  tryBindReviewSession,
  tryDisposeBoundReviewSession,
  tryRefreshReviewSessionStructure,
  type BoundReviewSession,
} from "../review/sessionLifecycle.js";
import {
  ackReviewNavigateCommand,
  readPendingReviewNavigate,
} from "../review/navigate.js";
import {
  abandonReviewTask,
  listReviewTasks,
  normalizeReviewTaskAnchor,
  postReviewTask,
  resolveReviewTask,
  reviewThreadRevision,
  type PostReviewTaskInput,
  type ReviewTask,
  type TaskMutationInput,
} from "../review/taskJournal.js";
import { readReviewSession } from "../review/sessionStore.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

export interface InternalVdiffLaunchFlags {
  internalWorker?: boolean;
}

type VdiffNavigateAckRequestContract = Parameters<typeof ackReviewNavigateCommand>[0];

type VdiffCommandOptions = { html?: string; fromDiff?: string; stdin?: boolean; c?: string; stream?: string; m?: string; noWindow?: boolean; window?: boolean } & InternalVdiffLaunchFlags;

export const INTERNAL_VDIFF_WORKER_ARG = "--__vdiff-worker";
// Marker that the detached worker was launched by the `...` alias, so the
// re-entered worker restores the commit-history pane. Plain `sd vdiff` and path
// targets omit it and stay two-pane.
export const INTERNAL_VDIFF_HISTORY_ARG = "--__vdiff-history";
const INTERNAL_VDIFF_WORKER_READY_CHANNEL_FD = 3;
const INTERNAL_VDIFF_WORKER_BOOTSTRAP_TIMEOUT_MS = 8_000;

interface LiveWorkerBootstrapState {
  readiness: VdiffWorkerReadiness | null;
  ready: boolean;
}

function createWorkerReadyChannel(state: LiveWorkerBootstrapState): VdiffWorkerReadyChannel {
  return {
    write(chunk: string): boolean {
      const lines = chunk.split(/\r?\n/).filter(Boolean);
      for (const line of lines) {
        const parsed = parseVdiffWorkerReadiness(line);
        if (parsed) {
          state.readiness = parsed;
          state.ready = true;
          return false;
        }
      }
      return true;
    },
    close() {
      state.ready = state.ready || Boolean(state.readiness);
    },
  };
}

type CreateWorkerDiagnosticPathsResultContract = { logPath: string; sessionPath: string };
function createWorkerDiagnosticPaths(sessionId: string, baseDir = process.cwd()): CreateWorkerDiagnosticPathsResultContract {
  const suffix = sessionId.replace(/[^a-z0-9._-]+/gi, "-").toLowerCase();
  return {
    logPath: path.join(baseDir, `.sd-vdiff-${suffix}.log`),
    sessionPath: path.join(baseDir, `.sd-vdiff-${suffix}.json`),
  };
}

export function emitWorkerReadiness(readyChannel?: VdiffWorkerReadyChannel, payload?: Partial<VdiffWorkerReadiness>): void {
  const readyMessage: VdiffWorkerReadiness = {
    ok: payload?.ok ?? true,
    sessionId: payload?.sessionId ?? "vdiff-worker",
    workerPid: payload?.workerPid ?? process.pid,
    url: payload?.url ?? "",
    mode: payload?.mode ?? "launch",
    window: payload?.window ?? "hidden",
    logPath: payload?.logPath ?? "",
    sessionPath: payload?.sessionPath ?? "",
    startedAt: payload?.startedAt ?? new Date().toISOString(),
    readyAt: payload?.readyAt ?? new Date().toISOString(),
    launcher: payload?.launcher,
    browserPid: payload?.browserPid,
    error: payload?.error,
    hint: payload?.hint,
    status: payload?.status,
    cwd: payload?.cwd,
    repoRoot: payload?.repoRoot,
    idleCloseReason: payload?.idleCloseReason,
  };
  writeVdiffWorkerReadiness(readyMessage);
  if (readyChannel) {
    sendVdiffWorkerReadiness(readyChannel, readyMessage);
  }
}

async function launchLiveForegroundWorker(noWindow: boolean, diagnosticsDir = process.cwd(), routeOpts?: { stream?: string; historyMax?: number; history?: boolean }): Promise<ResultSet> {
  const state: LiveWorkerBootstrapState = { readiness: null, ready: false };
  const readyChannel = createWorkerReadyChannel(state);
  const workerArgs = [INTERNAL_VDIFF_WORKER_ARG];
  // The history pane is enabled only by the `...` alias, so the worker re-entry
  // carries a marker to restore it; -m carries any non-default depth.
  if (routeOpts?.history) {
    workerArgs.push(INTERNAL_VDIFF_HISTORY_ARG);
  }
  if (routeOpts?.historyMax !== undefined) {
    workerArgs.push("-m", String(routeOpts.historyMax));
  }
  if (routeOpts?.stream) {
    workerArgs.push("-s", routeOpts.stream);
  }
  if (noWindow) {
    workerArgs.push("-w");
  }
  const launch = launchDetachedVdiffWorker(
    process.execPath,
    [process.argv[1] ?? "", "vdiff", ...workerArgs],
    readyChannel,
  );

  const deadline = Date.now() + INTERNAL_VDIFF_WORKER_BOOTSTRAP_TIMEOUT_MS;
  while (Date.now() < deadline && !state.ready) {
    await new Promise((resolve) => setTimeout(resolve, 10));
  }

  const readiness = state.readiness;
  if (readiness?.ok) {
    launch.closeReadyChannel?.();
    return windowResult(
      readiness.url,
      { ok: readiness.window === "launched", launcher: readiness.launcher, pid: readiness.browserPid, error: readiness.error },
      undefined,
      readiness,
    );
  }

  const sessionId = readiness?.sessionId ?? `vdiff-worker-${launch.pid ?? process.pid}`;
  const diagnostics = createWorkerDiagnosticPaths(sessionId, diagnosticsDir);
  if (!state.ready) {
    launch.closeReadyChannel?.();
    terminateDetachedVdiffWorker(launch.pid);
    return workerReadinessTimeoutResult(launch.pid ?? process.pid, sessionId, diagnostics.logPath, diagnostics.sessionPath);
  }
  launch.closeReadyChannel?.();
  return workerBootstrapFailureResult(readiness, launch.pid ?? process.pid, readiness?.error ?? "worker bootstrap failed", sessionId, diagnostics.logPath, diagnostics.sessionPath);
}

function workerBootstrapFailureResult(
  readiness: VdiffWorkerReadiness | null,
  workerPid: number,
  reason: string,
  sessionId: string,
  logPath: string,
  sessionPath: string,
): ResultSet {
  const failureReadiness: VdiffWorkerReadiness = {
    ok: false,
    status: "failed",
    sessionId,
    workerPid,
    url: "",
    mode: "worker",
    window: "unavailable",
    logPath,
    sessionPath,
    startedAt: readiness?.startedAt ?? new Date().toISOString(),
    readyAt: readiness?.readyAt ?? new Date().toISOString(),
    error: reason,
    hint: "worker bootstrap failed",
  };
  return windowResult("", { ok: false, error: reason }, undefined, failureReadiness);
}

function workerReadinessTimeoutResult(workerPid: number, sessionId: string, logPath: string, sessionPath: string): ResultSet {
  const timeoutReadiness: VdiffWorkerReadiness = {
    ok: false,
    status: "timeout",
    sessionId,
    workerPid,
    url: "",
    mode: "worker",
    window: "unavailable",
    logPath,
    sessionPath,
    startedAt: new Date().toISOString(),
    readyAt: new Date().toISOString(),
    error: "worker readiness timeout",
    hint: "worker bootstrap timed out",
  };
  return windowResult("", { ok: false, error: timeoutReadiness.error }, undefined, timeoutReadiness);
}

// The commit-history pane is opened by the `...` alias, which also forces the
// diff pane to the working tree. Plain `sd vdiff` and path targets stay two-pane.
// History is live-serve only: the viewer swaps the diff pane per selected commit,
// so it cannot be captured as a single self-contained `-o` artifact. `-m N`
// overrides how many submitted commits are listed.
export const VDIFF_HISTORY_TOKEN = REVIEW_HISTORY_TOKEN;

// The commit-history pane is opened by the `...` alias, so its depth is resolved
// from -m for those invocations.
export function resolveVdiffHistoryDepth(cmdOpts: VdiffCommandOptions): number {
  return resolveReviewHistoryDepth(cmdOpts);
}

// -m only bounds the commit-history pane, which is opened solely by the `...`
// alias. Reject -m without the alias so the flag never silently no-ops.
export function assertHistoryDepthAliasOnly(ellipsisAlias: boolean, cmdOpts: VdiffCommandOptions): void {
  assertReviewHistoryDepthAliasOnly("vdiff", ellipsisAlias, cmdOpts);
}

// Resolves whether the target is the `...` alias, which focuses the diff pane on
// the working tree and enables the commit-history pane. The alias is live-serve
// only, so it cannot be combined with -o. Plain `sd vdiff` and path targets
// stay two-pane.
export function resolveVdiffEllipsisAlias(
  target: string | undefined,
  cmdOpts: VdiffCommandOptions,
): boolean {
  if (!isReviewHistoryAlias(target)) {
    return false;
  }
  if (cmdOpts.html) {
    throw new SodaError({
      sdMessage: "soda: sd vdiff ... is live-serve only and cannot be combined with -o.",
      hint: "Open the live viewer without -o, or export a single commit with `sd vdiff -c <commit> -o <file>`.",
    });
  }
  return true;
}

export function registerVdiff(globals: SdGlobalOpts) {
  return async (targetOrCmdOpts: string | undefined | VdiffCommandOptions, maybeCmdOpts?: VdiffCommandOptions) => {
    const target = isRuntimeString(targetOrCmdOpts) || targetOrCmdOpts === undefined ? targetOrCmdOpts : undefined;
    const cmdOpts = isRuntimeString(targetOrCmdOpts) || targetOrCmdOpts === undefined ? (maybeCmdOpts ?? {}) : targetOrCmdOpts;
    const capturedDiffPath = cmdOpts.fromDiff;
    let ellipsisAlias = false;
    try {
      ellipsisAlias = resolveVdiffEllipsisAlias(target, cmdOpts);
      // Always validate selector conflicts, including for `...`: a positional
      // target (history token or otherwise) cannot be combined with -s,
      // -c, -i, or -p.
      assertReviewSourceSelector("vdiff", target, cmdOpts);
      // -m only bounds the history pane, so it requires the ... alias.
      assertHistoryDepthAliasOnly(ellipsisAlias, cmdOpts);
    } catch (err) {
      handleStandaloneError(err, globals);
    }
    // Perf capture is universal and opt-in: runCli installs the recorder onto
    // globals.perf when --perf / --perf-report / the repo toggle is active, and
    // runCli owns writing the report. vdiff only reads the active recorder and
    // emits its milestone spans into it.
    const perf = globals.perf;
    const finishBoot = startPerfMilestone(perf, "boot", { html: Boolean(cmdOpts.html), fromDiff: Boolean(capturedDiffPath), stream: Boolean(cmdOpts.stream) });
    const finishStream = cmdOpts.stream ? startPerfMilestone(perf, "stream", { stream: cmdOpts.stream }) : undefined;
    try {
      const workingDir = invocationWorkingDir(globals);
      if (capturedDiffPath || cmdOpts.stdin) {
        try {
          const bundle = cmdOpts.stdin
            ? readDiffJson(await readStdin(), "stdin")
            : readDiffFile(resolveFilesystemArtifactPath(workingDir, capturedDiffPath ?? ""));
          // Captured bundles (-p/-i) are offline and have no
          // repository binding, so they cannot list commit history. These
          // viewers stay two-pane; only repository-bound live viewers below get
          // the history pane.
          const offlineProviders: VdiffProviders = {
            getBundle: () => bundle,
            getManifest: () => bundle,
            getFile: undefined,
            getBlame: undefined,
            getSources: undefined,
            getSource: undefined,
          };
          const rs = cmdOpts.html
            ? writeHtmlResult(cmdOpts.html, bundle, workingDir, perf)
            : await serveResult(offlineProviders, undefined, perf);
          process.stdout.write(formatResult(rs));
        } catch (err) {
          handleStandaloneError(err, globals);
        }
        return;
      }

      // A positional .dpk pack is an offline, read-only artifact with no
      // repository binding, so it is served before the repo-bound runner and
      // works from any directory without an initialized soda repo. It renders
      // as a static two-pane view built from the pack's reconstructed diff and
      // never opens a live pending or history window. Selector conflicts
      // (-s/-c/-i/-p) are already rejected above.
      if (!ellipsisAlias && isRuntimeString(target) && target.toLowerCase().endsWith(".dpk")) {
        try {
          const dpkPath = path.isAbsolute(target) ? target : resolveFilesystemArtifactPath(workingDir, target);
          const dpkBundle = applyVdiffSourceMeta(
            resultSetToRecords(await buildDpkDiffResultSet(workingDir, dpkPath, true)),
            { kind: "dpk", id: target, dpkPath },
          );
          const offlineProviders: VdiffProviders = {
            getBundle: () => dpkBundle,
            getManifest: () => dpkBundle,
            getFile: undefined,
            getBlame: undefined,
            getSources: undefined,
            getSource: undefined,
          };
          const rs = cmdOpts.html
            ? writeHtmlResult(cmdOpts.html, dpkBundle, workingDir, perf)
            : await serveResult(offlineProviders, undefined, perf);
          process.stdout.write(formatResult(rs));
        } catch (err) {
          handleStandaloneError(err, globals);
        }
        return;
      }

      const runRepoCommand = cmdOpts.internalWorker ? runLiveReadCommand : runDiagnosticCommand;
      return await runRepoCommand("vdiff", globals, async (ctx) => {
        const noWindow = Boolean(cmdOpts.noWindow) || cmdOpts.window === false;
        // The `...` alias forces the diff pane to the working tree; every other
        // invocation resolves its own source. The commit-history pane is layered
        // on top of whichever diff pipeline is active.
        const resolvedSource = ellipsisAlias ? undefined : resolveReviewSource(ctx, target, cmdOpts);
        // The `...` alias always shows the working tree by default. Conflicting
        // -c/-s selectors are rejected upstream by
        // resolveVdiffSourceSelector, so the default view is deterministic.
        const activeDiffOptions = ellipsisAlias
          ? { c: /* SAFETY: asserted as string | undefined. */ undefined as string | undefined, stream: /* SAFETY: asserted as string | undefined. */ undefined as string | undefined }
          : { c: resolvedSource?.c ?? cmdOpts.c, stream: resolvedSource?.stream ?? cmdOpts.stream };
        const committedPreviewMode = Boolean(cmdOpts.c || (resolvedSource?.kind === "commit" || resolvedSource?.kind === "changelist"));
        if (!cmdOpts.html && !committedPreviewMode && !cmdOpts.internalWorker) {
          return launchLiveForegroundWorker(noWindow, path.join(ctx.workspaceDir, "vdiff"), { stream: activeDiffOptions.stream, historyMax: cmdOpts.m !== undefined ? resolveVdiffHistoryDepth(cmdOpts) : undefined, history: ellipsisAlias });
        }

        // The full bundle inlines every file's content. Static -o and the
        // read-only committed/stream previews use it; the live pending window pages
        // file bodies in from /file instead so it boots on the cheap manifest.
        const providers = createVdiffProviders({
          ctx,
          activeDiffOptions,
          resolvedSource,
          committedPreviewMode,
          ellipsisAlias,
          historyDepth: resolveVdiffHistoryDepth(cmdOpts),
          perf,
          operations: createVdiffProviderOperations(),
        });
        if (cmdOpts.html) {
          const rs = writeHtmlResult(cmdOpts.html, await providers.getBundle(), invocationWorkingDir(ctx.globals), perf);
          return rs;
        }
        const controller = new ReviewController(
          providers,
          (action) => handleVdiffAction(ctx, action, providers.getManifest),
        );
        let controllerQueue: Promise<unknown> = Promise.resolve();
        const enqueueController = <T>(operation: () => Promise<T>): Promise<T> => {
          const result = controllerQueue.then(operation);
          controllerQueue = result.then(() => undefined, () => undefined);
          return result;
        };
        const controlledProviders: VdiffProviders = {
          ...providers,
          getManifest: async () => {
            await enqueueController(() => controller.refresh());
            const snapshot = controller.snapshot();
            if (snapshot.error) {
              throw new Error(snapshot.error);
            }
            return snapshot.records;
          },
          getSource: providers.getSource
            ? async (id) => {
              await enqueueController(() => controller.selectSource(id));
              return controller.snapshot().records;
            }
            : undefined,
        };

        const readyChannel = cmdOpts.internalWorker ? workerReadyChannelFromFd() : undefined;
        // Every live serve persists its collapse/resize layout under .sd/, so
        // plain `sd vdiff` gets the same collapsible files pane as the `...`
        // history viewer. The commit-history providers are added only for the
        // `...` alias. Static -o returns earlier and never reaches here, so
        // exported snapshots stay two-pane.
        const liveExtras: Partial<VdiffServerOptions> = {
          layoutDir: path.join(ctx.workspaceDir, "vdiff"),
          // Runtime-owned Live: watch the working tree, not the browser.
          watchRoots: [ctx.repoRoot],
          // Auto-Live only for the mutable working set. Stream and commit
          // previews stay manual so a frozen review does not thrash.
          liveDefault: !activeDiffOptions.stream && !committedPreviewMode,
        };
        if (ellipsisAlias) {
          liveExtras.historyMode = true;
          liveExtras.getSources = providers.getSources;
          liveExtras.getSource = controlledProviders.getSource;
        }
        return serveResult(
          controlledProviders,
          async (action) => {
            await enqueueController(() => controller.dispatch(action));
            return controller.snapshot().records;
          },
          perf,
          readyChannel,
          noWindow,
          path.join(ctx.workspaceDir, "vdiff"),
          liveExtras,
        );
      });
    } finally {
      finishBoot?.();
      finishStream?.();
    }
  };
}

export function workerReadyChannelFromFd(): VdiffWorkerReadyChannel {
  return {
    write(chunk: string): boolean {
      try {
        fs.writeSync(INTERNAL_VDIFF_WORKER_READY_CHANNEL_FD, chunk);
        return true;
      } catch {
        return false;
      }
    },
  };
}

function writeHtmlResult(htmlPath: string, bundle: VdiffRecord[], cwd = process.cwd(), perf?: PerfRecorder): ResultSet {
  const finishBundle = startPerfMilestone(perf, "bundle", { htmlPath });
  try {
    const outPath = path.resolve(cwd, htmlPath);
    fs.mkdirSync(path.dirname(outPath), { recursive: true });
    const finishResolveContent = startPerfMilestone(perf, "vdiff:resolve-content-references");
    let normalizedBundle: VdiffRecord[];
    try {
      normalizedBundle = resolveContentReferences(bundle);
    } finally {
      finishResolveContent?.();
    }
    const finishHtmlWrite = startPerfMilestone(perf, "vdiff:html-write");
    try {
      fs.writeFileSync(outPath, renderVdiffHtml(normalizedBundle, undefined, { perfEnabled: Boolean(perf) }), "utf8");
    } finally {
      finishHtmlWrite?.();
    }

    const displayPath = path.relative(cwd, outPath).split(path.sep).join("/") || outPath;
    const rs = new ResultSet("vdiff");
    rs.addRecord(
      [
        { tag: "path", value: displayPath },
        { tag: "recordCount", value: bundle.length },
      ],
      `${displayPath} - visual diff written`,
    );
    return rs;
  } finally {
    finishBundle?.();
  }
}

// Kill switch for the launch/load path. `true` uses the progressive launcher:
// the window opens on an instant empty shell and the diff streams from /data
// after first paint. Flip to `false` to restore the legacy launcher, which
// computes the full bundle and inlines it in the initial document before the
// window opens. The legacy path is preserved intact for a clean rollback.
const USE_PROGRESSIVE_LAUNCHER = true;

async function serveResult(
  providers: VdiffProviders,
  handleAction?: <TUnparsed>(action: TUnparsed) => Promise<VdiffRecord[]>,
  perf?: PerfRecorder,
  readyChannel?: VdiffWorkerReadyChannel,
  noWindow = false,
  diagnosticsDir = process.cwd(),
  extra?: Partial<VdiffServerOptions>,
): Promise<ResultSet> {
  return USE_PROGRESSIVE_LAUNCHER
    ? serveProgressive(providers, handleAction, perf, readyChannel, noWindow, diagnosticsDir, extra)
    : serveLegacy(providers, handleAction, perf, extra);
}

async function serveProgressive(
  providers: VdiffProviders,
  handleAction?: <TUnparsed>(action: TUnparsed) => Promise<VdiffRecord[]>,
  perf?: PerfRecorder,
  readyChannel?: VdiffWorkerReadyChannel,
  noWindow = false,
  diagnosticsDir = process.cwd(),
  extra?: Partial<VdiffServerOptions>,
): Promise<ResultSet> {
  const getBundle = providers.getManifest;
  const getFile = providers.getFile;
  const getBlame = providers.getBlame;
  // The first diff computation is shared between the printed recordCount and the
  // client's initial /data fetch, so the cold path computes the bundle once.
  // Later /data refreshes recompute fresh from disk.
  let firstUsed = false;
  let firstBundle: Promise<VdiffRecord[]> | undefined;
  const computeFirst = (): Promise<VdiffRecord[]> => {
    if (!firstBundle) {
      firstBundle = Promise.resolve(getBundle());
    }
    return firstBundle;
  };
  const seededGetBundle = (): VdiffRecord[] | Promise<VdiffRecord[]> => {
    if (!firstUsed) {
      firstUsed = true;
      return computeFirst();
    }
    return getBundle();
  };

  const finishServer = startPerfMilestone(perf, "server", { mode: "progressive" });
  let boundSession: BoundReviewSession | null = null;
  const disposeBound = (): void => {
    tryDisposeBoundReviewSession(boundSession);
    boundSession = null;
  };
  const server = await startVdiffServer(seededGetBundle, handleAction, {
    onIdleClose: () => {
      disposeBound();
      process.exit(0);
    },
    shellFirst: true,
    getFile,
    getBlame,
    perf,
    onNote: async (input) => {
      const bound = boundSession;
      if (!bound) {
        throw new Error("review notes are unavailable until a soda workspace session binds");
      }
      const actor = input.actor?.trim() || "human";
      const action = input.action ?? "note";
      let task: ReviewTask;
      if (action === "resolve") {
        if (!input.taskId?.trim()) {
          throw new Error("taskId is required to resolve a thread");
        }
        const mutationInput: TaskMutationInput = {
          workspaceDir: bound.workspaceDir,
          sessionId: bound.sessionId,
          taskId: input.taskId,
          actor,
        };
        if (input.body?.trim()) {
          mutationInput.message = input.body.trim();
        }
        task = resolveReviewTask(mutationInput);
      } else if (action === "abandon") {
        if (!input.taskId?.trim()) {
          throw new Error("taskId is required to abandon a thread");
        }
        const mutationInput: TaskMutationInput = {
          workspaceDir: bound.workspaceDir,
          sessionId: bound.sessionId,
          taskId: input.taskId,
          actor,
        };
        if (input.body?.trim()) {
          mutationInput.message = input.body.trim();
        }
        task = abandonReviewTask(mutationInput);
      } else {
        const anchor = normalizeReviewTaskAnchor({
          file: input.file,
          line: input.line,
          hunkId: input.hunkId,
        });
        if (!input.body?.trim()) {
          throw new Error("note body is required");
        }
        const postInput: PostReviewTaskInput = {
          workspaceDir: bound.workspaceDir,
          sessionId: bound.sessionId,
          body: input.body,
          actor,
        };
        if (input.taskId?.trim()) {
          postInput.taskId = input.taskId;
        }
        if (anchor) {
          postInput.anchor = anchor;
        }
        task = postReviewTask(postInput);
      }
      const session = readReviewSession(bound.workspaceDir, bound.sessionId);
      const data: VdiffNoteResultContract = {
        taskId: task.taskId,
        threadId: task.threadId ?? task.taskId,
        status: task.status,
        state: task.state,
        queue: task.queue,
        body: task.body,
        messages: task.messages,
        openTaskCount: session?.manifest.openTaskCount ?? 0,
        rev: session?.manifest.rev ?? 0,
        threadRev: reviewThreadRevision(bound.workspaceDir, bound.sessionId),
        sessionId: bound.sessionId,
      };
      if (task.anchor) {
        data.anchor = task.anchor;
      }
      return data;
    },
    getThreads: async () => {
      const bound = boundSession;
      if (!bound) {
        throw new Error("review threads are unavailable until a soda workspace session binds");
      }
      const threads = listReviewTasks({
        workspaceDir: bound.workspaceDir,
        sessionId: bound.sessionId,
      });
      const result: VdiffThreadsResultContract = {
        threads,
        threadRev: reviewThreadRevision(bound.workspaceDir, bound.sessionId),
        sessionId: bound.sessionId,
      };
      return result;
    },
    getThreadRevision: () => {
      const bound = boundSession;
      if (!bound) {
        return 0;
      }
      return reviewThreadRevision(bound.workspaceDir, bound.sessionId);
    },
    getPendingNavigate: () => {
      const bound = boundSession;
      if (!bound) {
        return null;
      }
      return readPendingReviewNavigate(bound.workspaceDir, bound.sessionId);
    },
    onNavigateAck: (input) => {
      const bound = boundSession;
      if (!bound) {
        return;
      }
      const ackInput: VdiffNavigateAckRequestContract = {
        workspaceDir: bound.workspaceDir,
        sessionId: bound.sessionId,
        commandId: input.commandId,
        status: input.status,
      };
      if (input.error) {
        ackInput.error = input.error;
      }
      ackReviewNavigateCommand(ackInput);
    },
    ...extra,
  });
  installShutdown(server, disposeBound);

  const sessionId = `vdiff-worker-${process.pid}`;
  const diagnostics = createWorkerDiagnosticPaths(sessionId, diagnosticsDir);
  try {
    const startedAt = new Date().toISOString();
    boundSession = tryBindReviewSession({
      sessionId,
      surface: "vdiff",
      cwd: diagnosticsDir,
      runtime: {
        kind: "vdiff-worker",
        pid: process.pid,
        url: server.url,
        startedAt,
        heartbeatAt: startedAt,
        // vdiff browser applies agent navigation via /live + /navigate.
        capabilities: ["navigate"],
      },
    });
    void computeFirst().then((records) => {
      tryRefreshReviewSessionStructure(boundSession, records);
    });
    const readiness: VdiffWorkerReadiness | undefined = readyChannel
      ? {
        ok: true,
        status: "ready",
        sessionId,
        workerPid: process.pid,
        url: server.url,
        mode: "worker",
        window: noWindow ? "skipped" : "launching",
        logPath: diagnostics.logPath,
        // Diagnostic readiness file stays a loose JSON path. The unified agent
        // session lives under .sd/review/sessions and is listed by sd review.
        sessionPath: diagnostics.sessionPath,
        startedAt,
        readyAt: startedAt,
        cwd: diagnosticsDir,
      }
      : undefined;
    if (readiness) {
      emitWorkerReadiness(readyChannel, readiness);
      if (!noWindow) {
        void launchVdiffWindow(server.url).then((windowLaunch) => {
          emitWorkerReadiness(undefined, {
            ...readiness,
            window: windowLaunch.ok ? "launched" : "unavailable",
            launcher: windowLaunch.launcher,
            browserPid: windowLaunch.pid,
            error: windowLaunch.ok ? undefined : windowLaunch.error,
          });
        });
      }
    } else {
      const finishWindow = startPerfMilestone(perf, "window", { mode: "progressive" });
      try {
        const windowLaunch = await launchVdiffWindow(server.url);
        await computeFirst();
        const rs = windowResult(server.url, windowLaunch, undefined, {
          ok: true,
          sessionId,
          workerPid: process.pid,
          url: server.url,
          mode: "launch",
          window: windowLaunch.ok ? "launched" : "unavailable",
          logPath: diagnostics.logPath,
          sessionPath: diagnostics.sessionPath,
          startedAt,
          readyAt: new Date().toISOString(),
          launcher: windowLaunch.launcher,
          browserPid: windowLaunch.pid,
          cwd: diagnosticsDir,
        }, boundSession?.sessionDir);
        return rs;
      } finally {
        finishWindow?.();
      }
    }
    const rs = windowResult(server.url, { ok: false }, undefined, readiness, boundSession?.sessionDir);
    return rs;
  } finally {
    finishServer?.();
  }
}

async function serveLegacy(
  providers: VdiffProviders,
  handleAction?: <TUnparsed>(action: TUnparsed) => Promise<VdiffRecord[]>,
  perf?: PerfRecorder,
  extra?: Partial<VdiffServerOptions>,
): Promise<ResultSet> {
  const getBundle = providers.getManifest;
  const getFile = providers.getFile;
  const getBlame = providers.getBlame;
  // Compute the bundle once: it seeds the printed recordCount and the first page
  // render. Live refreshes (/data) recompute fresh from disk.
  const seed = await getBundle();
  let seedUsed = false;
  const seededGetBundle = (): VdiffRecord[] | Promise<VdiffRecord[]> => {
    if (!seedUsed) {
      seedUsed = true;
      return seed;
    }
    return getBundle();
  };
  const finishServer = startPerfMilestone(perf, "server", { mode: "legacy" });
  const finishWindow = startPerfMilestone(perf, "window", { mode: "legacy" });
  const server = await startVdiffServer(seededGetBundle, handleAction, {
    onIdleClose: () => process.exit(0),
    getFile,
    getBlame,
    perf,
    ...extra,
  });
  installShutdown(server);
  try {
    const windowLaunch = await launchVdiffWindow(server.url);
    const rs = windowResult(server.url, windowLaunch);
    return rs;
  } finally {
    finishWindow?.();
    finishServer?.();
  }
}

// Lifetime is gated on the page heartbeat (server self-close) and Ctrl+C, never
// on the spawned browser child: a shared persistent profile can hand the URL to
// a running browser and let our child exit at once.
function installShutdown(
  server: { close: () => Promise<void> },
  onShutdown?: () => void,
): void {
  process.once("SIGINT", () => {
    onShutdown?.();
    void server.close().finally(() => process.exit(0));
  });
}

function windowResult(
  url: string,
  windowLaunch: VdiffWindowLaunch,
  recordCount?: number | null,
  readiness?: VdiffWorkerReadiness | null,
  reviewSessionDir?: string | null,
): ResultSet {
  const rs = new ResultSet("vdiff");
  const resolvedWindow = readiness?.window ?? (windowLaunch.ok ? "launched" : "unavailable");
  const resolvedLauncher = readiness?.launcher ?? windowLaunch.launcher;
  const resolvedPid = readiness?.browserPid ?? windowLaunch.pid;
  rs.addRecord(
    [
      { tag: "url", value: url },
      { tag: "window", value: resolvedWindow },
      ...(resolvedLauncher ? [{ tag: "launcher", value: resolvedLauncher }] : []),
      ...(resolvedPid ? [{ tag: "pid", value: resolvedPid }] : []),
      ...(isRuntimeNumber(recordCount) ? [{ tag: "recordCount", value: recordCount }] : []),
      ...(readiness?.sessionId ? [{ tag: "sessionId", value: readiness.sessionId }] : []),
      ...(isRuntimeNumber(readiness?.workerPid) ? [{ tag: "workerPid", value: readiness.workerPid }] : []),
      ...(readiness?.logPath ? [{ tag: "logPath", value: readiness.logPath }] : []),
      ...(readiness?.sessionPath ? [{ tag: "sessionPath", value: readiness.sessionPath }] : []),
      ...(reviewSessionDir ? [{ tag: "reviewSessionDir", value: reviewSessionDir }] : []),
    ],
    windowMessage(url, windowLaunch, readiness),
  );
  return rs;
}

function windowMessage(url: string, windowLaunch: VdiffWindowLaunch, readiness?: VdiffWorkerReadiness | null): string {
  if (readiness?.ok && readiness.window === "launched") {
    return `sd vdiff opened an app window with ${readiness.launcher ?? windowLaunch.launcher ?? "the detached worker"}.`;
  }
  if (readiness?.ok === false || readiness?.status === "timeout" || readiness?.status === "failed") {
    return `sd vdiff worker bootstrap ${readiness.status ?? "failed"}.\n${readiness.error ?? "unknown error"}\nSession: ${readiness.sessionId}\nLog: ${readiness.logPath || "unavailable"}`;
  }
  const reason = `Could not open an app window: ${windowLaunch.error ?? "unknown error"}`;
  return `sd vdiff serving ${url}\n${reason}\nOpen that URL manually. Press Ctrl+C to stop.`;
}

export async function handleVdiffAction<TUnparsed>(
  ctx: SdContext,
  raw: TUnparsed,
  getBundle: () => VdiffRecord[] | Promise<VdiffRecord[]>,
): Promise<VdiffRecord[]> {
  if (!isRecord(raw)) {
    throw new SodaError({ sdMessage: "soda: invalid vdiff action payload." });
  }
  await withUnsubmitGuard(ctx.workspaceDir, async () => {
    assertUnsubmitRecoveryAccess(ctx.workspaceDir, ctx.wtName);
    await applyVdiffAction(ctx, raw);
  }, "shared", ctx.wtName, repoIdentity(ctx.repoRoot));
  return getBundle();
}

async function applyVdiffAction(
  ctx: SdContext,
  raw: JsonObject,
): Promise<void> {
  if (raw.action === "assign") {
    await moveFilesToChangelist(ctx, stringField(raw, "cl"), stringArrayField(raw, "files").map((file) => vdiffPathToAbs(ctx, file)));
    return;
  }
  if (raw.action === "chunk") {
    await moveChunkToChangelist(ctx, stringField(raw, "cl"), vdiffPathToAbs(ctx, stringField(raw, "file")), numberField(raw, "line"));
    return;
  }
  if (raw.action === "revert") {
    const files = stringArrayField(raw, "files");
    if (files.length === 0) {
      throw new SodaError({ sdMessage: "soda: vdiff revert action needs at least one file." });
    }
    await revertOpenedFiles(ctx, files.map((file) => vdiffPathToAbs(ctx, file)), {});
    return;
  }
  if (raw.action === "revertCl") {
    await revertOpenedFiles(ctx, [], { c: stringField(raw, "cl"), a: true });
    return;
  }
  if (raw.action === "submitCl") {
    await submitChangelist(ctx, { c: stringField(raw, "cl") });
    return;
  }
  if (raw.action === "resolveTakeRef") {
    await resolveTakeRef(ctx, stringField(raw, "path"), stringField(raw, "ref"));
    return;
  }
  if (raw.action === "resolveTakeChunk") {
    await resolveTakeChunk(ctx, stringField(raw, "path"), stringField(raw, "chunk"), stringField(raw, "ref"));
    return;
  }
  throw new SodaError({ sdMessage: `soda: unknown vdiff action ${String(raw.action)}.` });
}

/**
 * Accept one whole conflicted file by side ref identity, routed through the single
 * `applyResolution` funnel under the WORKSPACE lock with the same carry-journal
 * guard `sd resolve` uses, so a vdiff accept is byte-identical to the CLI path and
 * never clears a conflict an interrupted pull has not finished recording.
 */
async function resolveTakeRef(ctx: SdContext, file: string, ref: string): Promise<void> {
  const repoRel = mergePathToRepoRel(ctx, file);
  await withLock(ctx.workspaceDir, async () => {
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
    applyResolution(ctx, { kind: "take-ref", path: repoRel, ref });
  });
}

/**
 * Accept one conflict CHUNK by side ref identity. The file stays a carried
 * conflict until every chunk is decided; the funnel re-renders the worktree from
 * the structured decisions. Same lock + carry-journal guard as `sd resolve`.
 */
async function resolveTakeChunk(ctx: SdContext, file: string, chunkId: string, ref: string): Promise<void> {
  const repoRel = mergePathToRepoRel(ctx, file);
  await withLock(ctx.workspaceDir, async () => {
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
    applyResolution(ctx, { kind: "take-chunk-ref", path: repoRel, chunkId, ref });
  });
}

/**
 * Anchor a vdiff record path to the repo root. Record paths are repo-relative,
 * but the command layer resolves bare path args against the invocation working
 * directory, so a server started from a subdirectory would otherwise resolve
 * every action path outside the opened set.
 */
function vdiffPathToAbs(ctx: SdContext, file: string): string {
  return path.isAbsolute(file) ? file : path.join(ctx.repoRoot, file);
}

/**
 * Resolve a merge action's `path` to the repo-relative identity `applyResolution`
 * matches against. A merge record carries the conflict's repo-relative path, so it
 * is anchored to `ctx.repoRoot` rather than `process.cwd()`, keeping the action
 * independent of the server's working directory.
 */
function mergePathToRepoRel(ctx: SdContext, file: string): string {
  const abs = path.isAbsolute(file) ? file : path.join(ctx.repoRoot, file);
  return repoRelative(abs, ctx);
}

async function moveFilesToChangelist(ctx: SdContext, target: string, files: string[]): Promise<void> {
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }
  if (files.length === 0) {
    throw new SodaError({ sdMessage: "soda: vdiff assign action needs at least one file." });
  }

  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    ensureChangelist(state, target === DEFAULT_CL ? DEFAULT_CL : target);
    const seen = new Set<string>();
    for (const file of files) {
      const abs = resolveFileArg(file, ctx);
      const key = normalizePath(abs);
      if (seen.has(key)) {
        continue;
      }
      seen.add(key);

      const opened = findOpenedFile(state, abs);
      if (!opened) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }
      if (opened.cl === target) {
        continue;
      }

      const src = state.changelists[opened.cl];
      src.files = src.files.filter((f) => normalizePath(f.workspacePath) !== key);
      src.updatedAt = new Date().toISOString();
      dropAssignments(state.chunkOwnership, opened.file.depotPath, opened.cl);

      opened.file.auto = false;
      state.changelists[target].files.push(opened.file);
      state.changelists[target].updatedAt = new Date().toISOString();
    }
    pruneEmptyNamedChangelists(state);
  });
}

async function moveChunkToChangelist(ctx: SdContext, target: string, file: string, line: number): Promise<void> {
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }
  if (line < 1) {
    throw new SodaError({ sdMessage: `soda: invalid line range ${line}-${line}.` });
  }

  const abs = resolveFileArg(file, ctx);
  const depot = toDepotPath(abs, ctx);
  const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
  if (!fs.existsSync(abs)) {
    throw new SodaError({ sdMessage: `soda: ${file} does not exist.` });
  }

  const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
  if (headBytes === null) {
    throw new SodaError({ sdMessage: `soda: ${file} has no HEAD version; chunk assignment needs an existing text file.` });
  }
  const workBytes = fs.readFileSync(abs);
  const lo = line - 1;
  const hi = line;
  const selected = changeSegments(headBytes, workBytes).filter((segment) => {
    const segLo = segment.workStart;
    const segHi = segment.workStart + Math.max(segment.newLines.length, 1);
    return segLo < hi && lo < segHi;
  });
  if (selected.length === 0) {
    throw new SodaError({ sdMessage: `soda: no changed lines in ${file} within ${line}-${line}.` });
  }

  if (target === DEFAULT_CL) {
    await moveChunkToDefaultChangelist(ctx, depot, selected);
    return;
  }

  const assignments: ChunkAssignment[] = selected.map((segment) => ({
    headStart: segment.headStart,
    headLines: segment.headLines.length,
    cl: target,
    sig: chunkSignature(segment.headLines, segment.newLines),
  }));

  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership ?? {};
    const existing = ownership[depot] ?? [];
    const keep = existing.filter(
      (assignment) => !assignments.some((next) => next.headStart === assignment.headStart && next.headLines === assignment.headLines),
    );
    ownership[depot] = [...keep, ...assignments];
    state.chunkOwnership = ownership;

    ensureChangelist(state, target);
    const alreadyInTarget = state.changelists[target].files.some((f) => f.depotPath === depot);
    if (!alreadyInTarget) {
      const found = findOpenedFile(state, abs);
      state.changelists[target].files.push({
        workspacePath: abs,
        depotPath: depot,
        action: "edit",
        type: found?.file.type ?? "text",
        haveRev: found?.file.haveRev ?? "head",
        openedAt: new Date().toISOString(),
        auto: false,
      });
      state.changelists[target].updatedAt = new Date().toISOString();
    }
    pruneEmptyNamedChangelists(state);
  });
}

async function moveChunkToDefaultChangelist(
  ctx: SdContext,
  depot: string,
  selected: Array<{ headStart: number; headLines: Buffer[]; newLines: Buffer[] }>,
): Promise<void> {
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership;
    if (!ownership?.[depot]) {
      return;
    }
    const matches = (assignment: ChunkAssignment): boolean =>
      selected.some(
        (segment) =>
          (assignment.headStart === segment.headStart && assignment.headLines === segment.headLines.length) ||
          (assignment.sig !== undefined && assignment.sig === chunkSignature(segment.headLines, segment.newLines)),
      );
    const affectedCls = new Set(ownership[depot].filter(matches).map((assignment) => assignment.cl));
    const remaining = ownership[depot].filter((assignment) => !matches(assignment));
    if (remaining.length > 0) {
      ownership[depot] = remaining;
    } else {
      delete ownership[depot];
    }
    for (const cl of affectedCls) {
      const stillOwns = ownership[depot]?.some((assignment) => assignment.cl === cl);
      if (!stillOwns && state.changelists[cl]) {
        state.changelists[cl].files = state.changelists[cl].files.filter((file) => file.depotPath !== depot);
        state.changelists[cl].updatedAt = new Date().toISOString();
      }
    }
    pruneEmptyNamedChangelists(state);
  });
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

function stringField(record: JsonObject, key: string): string {
  const value = record[key];
  if (!isRuntimeString(value) || value.trim() === "") {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string.` });
  }
  return value.trim();
}

function stringArrayField(record: JsonObject, key: string): string[] {
  const value = record[key];
  if (!Array.isArray(value)) {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string array.` });
  }
  const items: string[] = [];
  for (const item of value) {
    if (!isRuntimeString(item) || item.trim() === "") {
      throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string array.` });
    }
    items.push(item.trim());
  }
  return items;
}

function numberField(record: JsonObject, key: string): number {
  const value = record[key];
  if (!isRuntimeNumber(value) || !Number.isInteger(value)) {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be an integer.` });
  }
  return value;
}

function handleStandaloneError<TUnparsed>(err: TUnparsed, _globals: SdGlobalOpts): never {
  if (err instanceof SodaError) {
    process.stdout.write(formatErrorJson("vdiff", err));
    process.exit(err.exitCode);
  }
  const msg = err instanceof Error ? err.message : String(err);
  process.stderr.write(`soda: internal error: ${msg}\n`);
  process.exit(2);
}
