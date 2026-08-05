import terminalKit from "terminal-kit";
import type { ReviewFrame } from "./frame.js";

const { terminal } = terminalKit;

export interface TerminalSessionDriver {
  enter(): void | Promise<void>;
  exit(): void | Promise<void>;
}

export interface TerminalSignalSource {
  once(event: "SIGINT" | "SIGTERM", listener: () => void): unknown;
  removeListener(event: "SIGINT" | "SIGTERM", listener: () => void): unknown;
}

export async function withTerminalSession<T>(
  driver: TerminalSessionDriver,
  work: () => T | Promise<T>,
  signals: TerminalSignalSource = process,
): Promise<T> {
  let rejectSignal!: (error: Error) => void;
  const signal = new Promise<never>((_resolve, reject) => {
    rejectSignal = reject;
  });
  const onSigint = () => rejectSignal(new Error("terminal session interrupted by SIGINT"));
  const onSigterm = () => rejectSignal(new Error("terminal session interrupted by SIGTERM"));
  signals.once("SIGINT", onSigint);
  signals.once("SIGTERM", onSigterm);
  try {
    await driver.enter();
    return await Promise.race([work(), signal]);
  } finally {
    signals.removeListener("SIGINT", onSigint);
    signals.removeListener("SIGTERM", onSigterm);
    await driver.exit();
  }
}

export interface InteractiveTerminalDriver extends TerminalSessionDriver {
  width(): number;
  height(): number;
  draw(frame: ReviewFrame): void;
  nextCommand(): Promise<TdiffTerminalCommand>;
  prompt(label: string): Promise<string>;
  confirm(label: string): Promise<boolean>;
}

export type TdiffTerminalCommand =
  | "exit"
  | "next"
  | "previous"
  | "source"
  | "assign"
  | "chunk"
  | "revert"
  | "revertCl"
  | "submitCl"
  | "resolveTakeRef"
  | "resolveTakeChunk";

export function createTerminalKitDriver(): InteractiveTerminalDriver {
  let entered = false;
  return {
    enter() {
      terminal.fullscreen(true);
      terminal.grabInput({ mouse: "button", safe: true });
      entered = true;
    },
    exit() {
      if (!entered) {
        return;
      }
      terminal.grabInput(false);
      terminal.fullscreen(false);
      entered = false;
    },
    width() {
      return terminal.width;
    },
    height() {
      return terminal.height;
    },
    draw(frame) {
      terminal.moveTo(1, 1);
      terminal.clear();
      for (const line of frame.lines) {
        terminal.noFormat(line);
        terminal.nextLine(1);
      }
    },
    nextCommand() {
      return new Promise((resolve) => {
        const onKey = (name: string) => {
          const command = terminalCommand(name);
          if (command) {
            terminal.off("key", onKey);
            resolve(command);
          }
        };
        terminal.on("key", onKey);
      });
    },
    async prompt(label) {
      terminal.moveTo(1, terminal.height);
      terminal.eraseLine();
      terminal.noFormat(`${label}: `);
      return (await terminal.inputField().promise) ?? "";
    },
    async confirm(label) {
      terminal.moveTo(1, terminal.height);
      terminal.eraseLine();
      terminal.noFormat(`${label} [y/N] `);
      return (await terminal.yesOrNo({ yes: ["y", "Y"], no: ["n", "N", "ENTER"] }).promise) ?? false;
    },
  };
}

function terminalCommand(name: string): TdiffTerminalCommand | undefined {
  const commands: Record<string, TdiffTerminalCommand> = {
    q: "exit",
    ESCAPE: "exit",
    CTRL_C: "exit",
    DOWN: "next",
    j: "next",
    UP: "previous",
    k: "previous",
    h: "source",
    a: "assign",
    c: "chunk",
    r: "revert",
    R: "revertCl",
    s: "submitCl",
    o: "resolveTakeRef",
    x: "resolveTakeChunk",
  };
  return commands[name];
}
