import { ReviewController } from "../review/controller.js";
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

export async function runInteractiveTdiff(
  controller: ReviewController,
  driver: InteractiveTerminalDriver,
): Promise<void> {
  let status = "loading";
  let scrollOffset = 0;
  let lastMaxScroll = 0;
  let focus: PaneFocus = "files";
  let lastFrame: ReviewFrame | undefined;
  const draw = () => {
    const snapshot = controller.snapshot();
    const frame = renderReviewFrame(snapshot.records, {
      width: driver.width(),
      height: driver.height(),
      selectedFileIndex: snapshot.selectedFileIndex,
      selectedFileId: snapshot.selectedFileId,
      status: snapshot.error || status,
      sources: snapshot.sources,
      scrollOffset,
      focus,
    });
    scrollOffset = frame.scrollOffset;
    lastMaxScroll = frame.maxScroll;
    lastFrame = frame;
    driver.draw(frame);
  };

  await withTerminalSession(driver, async () => {
    const unsubscribe = controller.subscribe(draw);
    try {
      await Promise.all([controller.refresh(), controller.loadSources()]);
      status = "ready";
      draw();
      while (true) {
        const command = await driver.nextCommand();
        if (command === "exit") {
          return;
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
      unsubscribe();
    }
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
