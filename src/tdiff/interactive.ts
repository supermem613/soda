import { createReviewFsWatch, type ReviewFsWatchHandle } from "../review/fsWatch.js";
import {
  createReviewLiveSession,
  formatReviewLiveStatus,
} from "../review/liveSession.js";
import { ReviewController } from "../review/controller.js";
import {
  tryBindReviewSession,
  tryDisposeBoundReviewSession,
  tryRefreshReviewSessionStructure,
  type BoundReviewSession,
} from "../review/sessionLifecycle.js";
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
  const sessionId = `tdiff-${process.pid}`;
  const startedAt = new Date().toISOString();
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
      draw();
      while (true) {
        const command = await nextInteractiveCommand(driver, liveSession.snapshot().enabled);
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
            command as TdiffMutationCommand,
            selected,
            await actionInput(command, driver),
          );
          if (
            tdiffActionRequiresConfirmation(command as TdiffMutationCommand)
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
  liveEnabled: boolean,
): Promise<TdiffTerminalCommand> {
  if (!liveEnabled) {
    return driver.nextCommand();
  }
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

async function actionInput(
  command: TdiffTerminalCommand,
  driver: InteractiveTerminalDriver,
): Promise<TdiffActionInput> {
  switch (command) {
    case "assign":
      return { cl: await driver.prompt("target changelist") };
    case "chunk":
      return {
        cl: await driver.prompt("target changelist"),
        line: await driver.prompt("worktree line"),
      };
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
