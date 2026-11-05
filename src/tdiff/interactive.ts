import { createReviewFsWatch, type ReviewFsWatchHandle } from "../review/fsWatch.js";
import {
  createReviewLiveSession,
  formatReviewLiveStatus,
} from "../review/liveSession.js";
import { ReviewController } from "../review/controller.js";
import { getReviewFiles } from "../review/fileIndex.js";
import {
  ackReviewNavigateCommand,
  readPendingReviewNavigate,
} from "../review/navigate.js";
import type { VdiffRecord } from "../review/records.js";
import {
  tryBindReviewSession,
  tryDisposeBoundReviewSession,
  tryRefreshReviewSessionStructure,
  type BoundReviewSession,
} from "../review/sessionLifecycle.js";
import {
  abandonReviewTask,
  listReviewTasks,
  normalizeReviewTaskAnchor,
  postReviewTask,
  resolveReviewTask,
  type PostReviewTaskInput,
  type ReviewTask,
  type TaskMutationInput,
} from "../review/taskJournal.js";
import {
  buildTdiffAction,
  tdiffActionRequiresConfirmation,
  type TdiffActionInput,
  type TdiffMutationCommand,
} from "./actions.js";
import {
  hitTestReviewFrame,
  renderReviewFrame,
  type PaneFocus,
  type ReviewFrame,
} from "./frame.js";
import { withTerminalSession, type InteractiveTerminalDriver, type TdiffTerminalCommand } from "./terminal.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";
import type { JsonObject, JsonValue } from "../domain/json.js";

// Measured with Live on: 1000ms keeps terminal redraws calm while still catching
// FS-watch-coalesced saves that already debounced at 150ms.
const TDIFF_LIVE_POLL_MS = 1000;

export interface RunInteractiveTdiffOptions {
  watchRoots?: string[];
  /** Repo root used to bind the unified review session when a soda workspace exists. */
  repoRoot?: string;
  cwd?: string;
}

export async function runInteractiveTdiff(
  controller: ReviewController,
  driver: InteractiveTerminalDriver,
  options?: RunInteractiveTdiffOptions,
): Promise<void> {
  let status = "loading";
  let scrollOffset = 0;
  let lastMaxScroll = 0;
  let focus: PaneFocus = "files";
  let lastFrame: ReviewFrame | undefined;
  let pendingWatchReload = false;
  const liveSession = createReviewLiveSession();
  let fsWatch: ReviewFsWatchHandle | undefined;
  let boundSession: BoundReviewSession | null = null;
  let overlayOpen = false;
  let overlayComposer = "";
  let selectedTaskId: string | undefined;
  // tdiff has no independent line cursor yet. Compose and navigate share this line.
  let selectedLine = 1;
  let threads: ReviewTask[] = [];
  const sessionId = `tdiff-${process.pid}`;
  const startedAt = new Date().toISOString();
  const refreshThreads = (): void => {
    if (!boundSession) {
      threads = [];
      return;
    }
    try {
      threads = listReviewTasks({
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
      });
    } catch {
      // Parallel tdiff tests and UI close can delete the pid-keyed session while we list.
      threads = [];
      return;
    }
    if (selectedTaskId && !threads.some((thread) => thread.taskId === selectedTaskId)) {
      selectedTaskId = threads[0]?.taskId;
    }
  };

  const handleThreadCommand = async (
    command: Extract<
      TdiffTerminalCommand,
      "threadOverlay" | "threadCompose" | "threadReply" | "threadResolve" | "threadAbandon"
    >,
    terminal: InteractiveTerminalDriver,
  ): Promise<string> => {
    if (command === "threadOverlay") {
      overlayOpen = !overlayOpen;
      refreshThreads();
      return overlayOpen ? "threads open" : "threads closed";
    }
    if (!boundSession) {
      return "review notes are unavailable until a soda workspace session binds";
    }
    overlayOpen = true;
    const file = selectedFilePath(controller);
    if (command === "threadCompose") {
      const body = (await terminal.prompt("note")).trim();
      overlayComposer = body;
      if (!body) {
        return "compose cancelled";
      }
      const anchor = normalizeReviewTaskAnchor({
        file,
        line: selectedLine,
      });
      const postInput: PostReviewTaskInput = {
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        body,
        actor: "human",
      };
      if (anchor) {
        postInput.anchor = anchor;
      }
      const task = postReviewTask(postInput);
      selectedTaskId = task.taskId;
      refreshThreads();
      return `note ${task.taskId}`;
    }
    if (!selectedTaskId) {
      refreshThreads();
      selectedTaskId = threads[0]?.taskId;
    }
    if (!selectedTaskId) {
      return "no selected thread";
    }
    if (command === "threadReply") {
      const body = (await terminal.prompt("reply")).trim();
      overlayComposer = body;
      if (!body) {
        return "reply cancelled";
      }
      postReviewTask({
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        taskId: selectedTaskId,
        body,
        actor: "human",
      });
      refreshThreads();
      return `reply ${selectedTaskId}`;
    }
    const message = (await terminal.prompt(command === "threadResolve" ? "resolve message" : "abandon message")).trim();
    overlayComposer = message;
    if (command === "threadResolve") {
      const mutationInput: TaskMutationInput = {
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        taskId: selectedTaskId,
        actor: "human",
      };
      if (message) {
        mutationInput.message = message;
      }
      resolveReviewTask(mutationInput);
      refreshThreads();
      return `resolved ${selectedTaskId}`;
    }
    const mutationInput: TaskMutationInput = {
      workspaceDir: boundSession.workspaceDir,
      sessionId: boundSession.sessionId,
      taskId: selectedTaskId,
      actor: "human",
    };
    if (message) {
      mutationInput.message = message;
    }
    abandonReviewTask(mutationInput);
    refreshThreads();
    return `abandoned ${selectedTaskId}`;
  };

  const applyPendingNavigate = async (): Promise<boolean> => {
    if (!boundSession) {
      return false;
    }
    const pending = readPendingReviewNavigate(boundSession.workspaceDir, boundSession.sessionId);
    if (!pending) {
      return false;
    }
    const files = getReviewFiles(
      /* SAFETY: ReviewController snapshots expose normalized JSON records. */
      controller.snapshot().records as VdiffRecord[],
    );
    const index = files.findIndex((file) => file.path === pending.target.file);
    if (index < 0) {
      ackReviewNavigateCommand({
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        commandId: pending.id,
        status: "failed",
        error: `file not in review: ${pending.target.file}`,
      });
      status = `navigate failed ${pending.target.file}`;
      return true;
    }
    await controller.selectFileIndex(index);
    if (isRuntimeNumber(pending.target.line)) {
      selectedLine = pending.target.line;
    }
    scrollOffset = 0;
    ackReviewNavigateCommand({
      workspaceDir: boundSession.workspaceDir,
      sessionId: boundSession.sessionId,
      commandId: pending.id,
      status: "applied",
    });
    status = `navigate ${pending.target.file}`;
    return true;
  };

  boundSession = tryBindReviewSession({
    sessionId,
    surface: "tdiff",
    cwd: options?.cwd ?? process.cwd(),
    repoRootHint: options?.repoRoot,
    runtime: {
      kind: "tdiff-process",
      pid: process.pid,
      startedAt,
      heartbeatAt: startedAt,
      // tdiff applies agent navigation from runtime/command.json on liveTick.
      capabilities: ["navigate"],
    },
  });

  const draw = (): void => {
    const snapshot = controller.snapshot();
    const liveLabel = formatReviewLiveStatus(liveSession.snapshot());
    const frame = renderReviewFrame(snapshot.records, {
      width: driver.width(),
      height: driver.height(),
      selectedFileIndex: snapshot.selectedFileIndex,
      selectedFileId: snapshot.selectedFileId,
      status: snapshot.error || `${status} · ${liveLabel}`,
      sources: snapshot.sources,
      scrollOffset,
      focus,
      threads,
      overlay: overlayOpen
        ? {
          open: true,
          file: selectedFilePath(controller),
          line: selectedLine,
          selectedTaskId,
          composer: overlayComposer,
          threads,
        }
        : undefined,
    });
    scrollOffset = frame.scrollOffset;
    lastMaxScroll = frame.maxScroll;
    lastFrame = frame;
    driver.draw(frame);
  };

  const applyReload = async (silent: boolean): Promise<void> => {
    liveSession.beginRefresh();
    draw();
    try {
      await controller.refresh();
      const snapshot = controller.snapshot();
      if (snapshot.error) {
        liveSession.endRefreshError(snapshot.error);
        status = snapshot.error;
      } else {
        liveSession.endRefreshOk();
        status = silent ? "live updated" : "reloaded";
        tryRefreshReviewSessionStructure(boundSession, snapshot.records);
        refreshThreads();
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      liveSession.endRefreshError(message);
      status = message;
    }
    pendingWatchReload = false;
    draw();
  };

  await withTerminalSession(driver, async () => {
    const unsubscribe = controller.subscribe(draw);
    const unsubscribeLive = liveSession.subscribe(() => {
      draw();
    });
    if (options?.watchRoots?.length) {
      fsWatch = createReviewFsWatch({
        roots: options.watchRoots,
        onChange() {
          pendingWatchReload = true;
          if (liveSession.snapshot().enabled) {
            liveSession.markStale("workspace changed");
          }
        },
      });
    }
    try {
      await Promise.all([controller.refresh(), controller.loadSources()]);
      status = "ready";
      tryRefreshReviewSessionStructure(boundSession, controller.snapshot().records);
      refreshThreads();
      draw();
      while (true) {
        const command = await nextInteractiveCommand(driver);
        if (command === "exit") {
          return;
        }
        if (command === "toggleLive") {
          const next = !liveSession.snapshot().enabled;
          liveSession.setEnabled(next);
          status = next ? "live on" : "live off";
          if (next) {
            await applyReload(true);
          } else {
            draw();
          }
          continue;
        }
        if (command === "reload") {
          await applyReload(false);
          continue;
        }
        if (command === "liveTick") {
          if (pendingWatchReload) {
            await applyReload(true);
          }
          const navigated = await applyPendingNavigate();
          if (navigated && !pendingWatchReload) {
            draw();
          }
          continue;
        }
        if (command === "next" || command === "previous") {
          await controller.selectNextFile(command === "next" ? 1 : -1);
          scrollOffset = 0;
          draw();
          continue;
        }
        if (command === "focusNext" || command === "focusPrevious") {
          focus = cycleFocus(focus, command === "focusNext" ? 1 : -1);
          draw();
          continue;
        }
        if (command === "mouseClick") {
          const mouse = driver.mousePosition();
          const target = mouse && lastFrame ? hitTestReviewFrame(lastFrame, mouse.x, mouse.y) : undefined;
          if (target?.kind === "file") {
            focus = "files";
            await controller.selectFileIndex(target.index);
            scrollOffset = 0;
            continue;
          } else if (target?.kind === "pane") {
            focus = target.pane;
            draw();
          }
          continue;
        }
        if (
          command === "scrollDown"
          || command === "scrollUp"
          || command === "pageDown"
          || command === "pageUp"
          || command === "scrollTop"
          || command === "scrollBottom"
        ) {
          const mouse = driver.mousePosition();
          const mouseTarget = mouse && lastFrame ? hitTestReviewFrame(lastFrame, mouse.x, mouse.y) : undefined;
          if (focus === "files" || mouseTarget?.kind === "file") {
            await controller.selectNextFile(
              command === "scrollDown" || command === "pageDown" || command === "scrollBottom" ? 1 : -1,
            );
            scrollOffset = 0;
            draw();
            continue;
          }
          const page = Math.max(1, driver.height() - 6);
          const lineStep = mouse ? Math.max(1, Math.floor(page / 4)) : 1;
          if (command === "scrollDown") {
            scrollOffset = Math.min(lastMaxScroll, scrollOffset + lineStep);
          } else if (command === "scrollUp") {
            scrollOffset = Math.max(0, scrollOffset - lineStep);
          } else if (command === "pageDown") {
            scrollOffset = Math.min(lastMaxScroll, scrollOffset + page);
          } else if (command === "pageUp") {
            scrollOffset = Math.max(0, scrollOffset - page);
          } else if (command === "scrollTop") {
            scrollOffset = 0;
          } else {
            scrollOffset = lastMaxScroll;
          }

          draw();
          continue;
        }
        if (
          command === "threadOverlay"
          || command === "threadCompose"
          || command === "threadReply"
          || command === "threadResolve"
          || command === "threadAbandon"
        ) {
          status = await handleThreadCommand(command, driver);
          draw();
          continue;
        }
        if (command === "source") {
          const source = await driver.prompt("source id");
          if (source) {
            await controller.selectSource(source);
            scrollOffset = 0;
            status = `source ${source}`;
            draw();
          }
          continue;
        }

        const selected = controller.selectedRecord();
        if (!selected) {
          status = "no selected record";
          draw();
          continue;
        }
        try {
          status = `running ${command}`;
          draw();
          const action = buildTdiffAction(
            /* SAFETY: asserted as TdiffMutationCommand. */ command as TdiffMutationCommand,
            selected,
            await actionInput(command, driver, selected, controller.snapshot().records),
          );
          if (
            tdiffActionRequiresConfirmation(/* SAFETY: asserted as TdiffMutationCommand. */ command as TdiffMutationCommand)
            && !await driver.confirm(`confirm ${command} ${JSON.stringify(action)}`)
          ) {
            status = `${command} cancelled`;
            draw();
            continue;
          }
          await controller.dispatch(action);
          status = `${command} complete`;
        } catch (err) {
          status = err instanceof Error ? err.message : String(err);
        }
        draw();
      }
    } finally {
      unsubscribeLive();
      unsubscribe();
      fsWatch?.close();
      tryDisposeBoundReviewSession(boundSession);
      boundSession = null;
    }
  });
}

async function nextInteractiveCommand(
  driver: InteractiveTerminalDriver,
): Promise<TdiffTerminalCommand> {
  // Always poll so agent navigate applies without a keypress. Live reload
  // uses the same tick. Measured with Live on: 1000ms keeps redraws calm.
  return driver.nextCommand({
    timeoutMs: TDIFF_LIVE_POLL_MS,
    timeoutCommand: "liveTick",
  });
}

function cycleFocus(focus: PaneFocus, delta: number): PaneFocus {
  const panes: PaneFocus[] = ["files", "original", "modified"];
  const index = panes.indexOf(focus);
  return panes[(index + delta + panes.length) % panes.length];
}

function selectedFilePath(controller: ReviewController): string {
  const selected = controller.selectedRecord();
  if (selected && "path" in selected && isRuntimeString(selected.path) && selected.path.trim()) {
    return selected.path.trim();
  }
  return "";
}

async function actionInput(
  command: TdiffTerminalCommand,
  driver: InteractiveTerminalDriver,
  selected: VdiffRecord,
  records: readonly VdiffRecord[],
): Promise<TdiffActionInput> {
  switch (command) {
    case "assign":
      return { cl: await driver.prompt("target changelist") };
    case "chunk": {
      const cl = await driver.prompt("target changelist");
      const line = await driver.prompt("worktree line");
      const selectedPath = isRuntimeString(selected.path) ? selected.path : "";
      const numericLine = Number.parseInt(line, 10);
      if (!selectedPath || !Number.isInteger(numericLine) || numericLine <= 0) {
        return { cl, line };
      }
      const selectedCl = isRuntimeString(selected.cl) && selected.cl.trim() ? selected.cl : undefined;
      const fileChunks = records.filter((record) =>
        record.kind === "chunk" && record.path === selectedPath);
      const hasSourceIdentity = fileChunks.some((record) =>
        (isRuntimeString(record.regionRef) && record.regionRef.trim() !== "") ||
        (isRuntimeString(record.sourceToken) && record.sourceToken.trim() !== ""));
      const candidates = fileChunks.filter((record) => {
        const range = displayedChunkRange(record, selectedCl);
        if (!range) {
          return false;
        }
        return range.worktreeLines === 0
          ? numericLine === range.worktreeStart
          : numericLine >= range.worktreeStart && numericLine < range.worktreeStart + range.worktreeLines;
      });
      if (candidates.length === 0) {
        if (hasSourceIdentity) {
          throw new Error(`OWNERSHIP_CHANGED: no displayed ownership region covers worktree line ${numericLine}; refresh the review`);
        }
        return { cl, line };
      }
      const sourceBound = candidates.filter(isSourceBoundChunk);
      if (sourceBound.length !== candidates.length) {
        if (hasSourceIdentity) {
          throw new Error("OWNERSHIP_CHANGED: displayed region identity is incomplete; refresh the review");
        }
        if (candidates.length === 1) {
          return { cl, line };
        }
        throw new Error("multiple ownership regions cover this line but a full region reference is unavailable; refresh the review");
      }
      if (candidates.length === 1) {
        const region = sourceBound[0];
        return {
          cl,
          line,
          regionRef: region.regionRef,
          sourceToken: region.sourceToken,
        };
      }
      const regionRef = await driver.prompt(`full region reference (${sourceBound.map((record) => String(record.regionRef)).join(", ")})`);
      const region = sourceBound.find((record) => record.regionRef === regionRef);
      if (!region) {
        throw new Error("a matching full region reference is required for this line");
      }
      return { cl, line, regionRef: region.regionRef, sourceToken: region.sourceToken };
    }
    case "resolveTakeRef":
      return { ref: await driver.prompt("reference") };
    case "resolveTakeChunk":
      return {
        chunk: await driver.prompt("chunk id"),
        ref: await driver.prompt("reference"),
      };
    default:
      return {};
  }
}

function isSourceBoundChunk(
  record: VdiffRecord,
): record is VdiffRecord & { regionRef: string; sourceToken: string } {
  return isRuntimeString(record.regionRef) && record.regionRef.trim() !== "" &&
    isRuntimeString(record.sourceToken) && record.sourceToken.trim() !== "";
}

function displayedChunkRange(
  record: VdiffRecord,
  selectedCl: string | undefined,
): { worktreeStart: number; worktreeLines: number } | null {
  let range: JsonObject = record;
  const hasSourceIdentity =
    (isRuntimeString(record.regionRef) && record.regionRef.trim() !== "") ||
    (isRuntimeString(record.sourceToken) && record.sourceToken.trim() !== "");
  if (selectedCl && record.displayRanges === undefined && hasSourceIdentity) {
    return null;
  }
  if (selectedCl && record.displayRanges !== undefined) {
    const displayRanges = record.displayRanges;
    if (!isJsonRecordObject(displayRanges)) {
      return null;
    }
    const scopedRange = displayRanges[selectedCl];
    if (!isJsonRecordObject(scopedRange)) {
      return null;
    }
    range = scopedRange;
  }
  const worktreeStart = range.worktreeStart;
  const worktreeLines = range.worktreeLines;
  if (!isRuntimeNumber(worktreeStart) || !Number.isSafeInteger(worktreeStart) || worktreeStart < 1 ||
    !isRuntimeNumber(worktreeLines) || !Number.isSafeInteger(worktreeLines) || worktreeLines < 0) {
    return null;
  }
  return { worktreeStart, worktreeLines };
}

function isJsonRecordObject(value: JsonValue | undefined): value is JsonObject {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}
