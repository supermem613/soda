import terminalKit from "terminal-kit";
import { SodaError } from "../errors.js";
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
  const onSigint = () => rejectSignal(new SodaError({
    sdMessage: "soda: terminal review interrupted by SIGINT.",
    exitCode: 130,
  }));
  const onSigterm = () => rejectSignal(new SodaError({
    sdMessage: "soda: terminal review interrupted by SIGTERM.",
    exitCode: 143,
  }));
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

export function createTerminalKitDriver(term: typeof terminal = terminal): InteractiveTerminalDriver {
  let entered = false;
  return {
    enter() {
      term.fullscreen(true);
      entered = true;
      try {
        term.grabInput({ mouse: "button", safe: true });
      } catch (err) {
        term.fullscreen(false);
        entered = false;
        throw err;
      }
    },
    exit() {
      if (!entered) {
        return;
      }
      try {
        term.grabInput(false);
      } finally {
        term.fullscreen(false);
        entered = false;
      }
    },
    width() {
      return term.width;
    },
    height() {
      return term.height;
    },
    draw(frame) {
      term.moveTo(1, 1);
      term.clear();
      for (const line of frame.lines) {
        term.noFormat(line);
        term.nextLine(1);
      }
    },
    nextCommand() {
      return new Promise((resolve) => {
        const onKey = (name: string) => {
          const command = terminalCommand(name);
          if (command) {
            term.off("key", onKey);
            resolve(command);
          }
        };
        term.on("key", onKey);
      });
    },
    async prompt(label) {
      term.moveTo(1, term.height);
      term.eraseLine();
      term.noFormat(`${label}: `);
      return (await term.inputField().promise) ?? "";
    },
    async confirm(label) {
      term.moveTo(1, term.height);
      term.eraseLine();
      term.noFormat(`${label} [y/N] `);
      return (await term.yesOrNo({ yes: ["y", "Y"], no: ["n", "N", "ENTER"] }).promise) ?? false;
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
