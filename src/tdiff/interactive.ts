import { ReviewController } from "../review/controller.js";
import {
  buildTdiffAction,
  tdiffActionRequiresConfirmation,
  type TdiffActionInput,
  type TdiffMutationCommand,
} from "./actions.js";
import { renderReviewFrame } from "./frame.js";
import { withTerminalSession, type InteractiveTerminalDriver, type TdiffTerminalCommand } from "./terminal.js";

export async function runInteractiveTdiff(
  controller: ReviewController,
  driver: InteractiveTerminalDriver,
): Promise<void> {
  let status = "loading";
  let scrollOffset = 0;
  let lastMaxScroll = 0;
  const draw = () => {
    const snapshot = controller.snapshot();
    const frame = renderReviewFrame(snapshot.records, {
      width: driver.width(),
      height: driver.height(),
      selectedFileIndex: snapshot.selectedFileIndex,
      status: snapshot.error || status,
      sources: snapshot.sources,
      scrollOffset,
    });
    scrollOffset = frame.scrollOffset;
    lastMaxScroll = frame.maxScroll;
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
        if (
          command === "scrollDown"
          || command === "scrollUp"
          || command === "pageDown"
          || command === "pageUp"
          || command === "scrollTop"
          || command === "scrollBottom"
        ) {
          const page = Math.max(1, driver.height() - 6);
          if (command === "scrollDown") {
            scrollOffset = Math.min(lastMaxScroll, scrollOffset + 1);
          } else if (command === "scrollUp") {
            scrollOffset = Math.max(0, scrollOffset - 1);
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
