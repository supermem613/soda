import terminalKit from "terminal-kit";
import { SodaError } from "../errors.js";
import type { FrameSegment, FrameStyle, ReviewFrame } from "./frame.js";
import { isRuntimeNumber } from "../domain/runtime-type.js";

const { terminal } = terminalKit;

export interface TerminalSessionDriver {
  enter(): void | Promise<void>;
  exit(): void | Promise<void>;
}

export interface TerminalSignalSource {
  once(event: "SIGINT" | "SIGTERM", listener: () => void): void;
  removeListener(event: "SIGINT" | "SIGTERM", listener: () => void): void;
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
  nextCommand(options?: {
    timeoutMs?: number;
    timeoutCommand?: TdiffTerminalCommand;
  }): Promise<TdiffTerminalCommand>;
  mousePosition(): { x: number; y: number } | undefined;
  prompt(label: string): Promise<string>;
  confirm(label: string): Promise<boolean>;
}

export type TdiffTerminalCommand =
  | "exit"
  | "next"
  | "previous"
  | "scrollDown"
  | "scrollUp"
  | "pageDown"
  | "pageUp"
  | "scrollTop"
  | "scrollBottom"
  | "focusNext"
  | "focusPrevious"
  | "mouseClick"
  | "source"
  | "reload"
  | "liveTick"
  | "toggleLive"
  | "assign"
  | "chunk"
  | "revert"
  | "revertCl"
  | "submitCl"
  | "resolveTakeRef"
  | "resolveTakeChunk"
  | "threadOverlay"
  | "threadCompose"
  | "threadReply"
  | "threadResolve"
  | "threadAbandon";

export function createTerminalKitDriver(term: typeof terminal = terminal): InteractiveTerminalDriver {
  let entered = false;
  let lastMousePosition: { x: number; y: number } | undefined;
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
      for (const row of frame.rows) {
        for (const segment of row) {
          drawSegment(term, segment);
        }
        term.nextLine(1);
      }
    },
    nextCommand(options) {
      return new Promise((resolve) => {
        let settled = false;
        let timer: ReturnType<typeof setTimeout> | undefined;
        const finish = (command: TdiffTerminalCommand) => {
          if (settled) {
            return;
          }
          settled = true;
          if (timer) {
            clearTimeout(timer);
          }
          term.off("key", onKey);
          term.off("mouse", onMouse);
          resolve(command);
        };
        const onKey = (name: string) => {
          lastMousePosition = undefined;
          const command = terminalCommand(name);
          if (command) {
            finish(command);
          }
        };
        const onMouse = (name: string, data?: { x?: number; y?: number }) => {
          if (isRuntimeNumber(data?.x) && isRuntimeNumber(data.y)) {
            lastMousePosition = { x: data.x, y: data.y };
          }
          if (name === "MOUSE_WHEEL_UP") {
            finish("scrollUp");
          } else if (name === "MOUSE_WHEEL_DOWN") {
            finish("scrollDown");
          } else if (name === "MOUSE_LEFT_BUTTON_PRESSED") {
            finish("mouseClick");
          }
        };
        term.on("key", onKey);
        term.on("mouse", onMouse);
        if (options?.timeoutMs !== undefined && options.timeoutMs >= 0 && options.timeoutCommand) {
          timer = setTimeout(() => {
            finish(options.timeoutCommand!);
          }, options.timeoutMs);
        }
      });
    },
    mousePosition() {
      return lastMousePosition;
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

function drawSegment(term: typeof terminal, segment: FrameSegment): void {
  const painter = stylePainter(term, segment.style);
  painter.noFormat(segment.text);
}

function stylePainter(term: typeof terminal, style: FrameStyle) {
  switch (style) {
    case "header":
      return term.bgBlue.white.bold;
    case "sidebar-selected":
      return term.bgBrightBlack.white.bold;
    case "sidebar-title":
    case "column-header":
      return term.cyan.bold;
    case "column-header-focused":
      return term.bgCyan.black.bold;
    case "file-header":
      return term.white.bold;
    case "add":
      return term.green;
    case "delete":
      return term.red;
    case "hunk":
      return term.cyan;
    case "muted":
    case "sidebar":
      return term.gray;
    case "status":
      return term.bgBrightBlack.white;
    case "scroll-add":
      return term.green;
    case "scroll-delete":
      return term.red;
    case "scroll-thumb":
      return term.cyan.bold;
    case "border":
    case "separator":
      return term.brightBlack;
    default:
      return term;
  }
}

export function terminalCommand(name: string): TdiffTerminalCommand | undefined {
  const commands = {
    q: "exit",
    ESCAPE: "exit",
    CTRL_C: "exit",
    DOWN: "scrollDown",
    j: "next",
    UP: "scrollUp",
    k: "previous",
    TAB: "focusNext",
    SHIFT_TAB: "focusPrevious",
    PAGE_DOWN: "pageDown",
    PAGE_UP: "pageUp",
    HOME: "scrollTop",
    END: "scrollBottom",
    h: "source",
    u: "reload",
    L: "toggleLive",
    a: "assign",
    c: "chunk",
    r: "revert",
    R: "revertCl",
    s: "submitCl",
    o: "resolveTakeRef",
    x: "resolveTakeChunk",
    t: "threadOverlay",
    n: "threadCompose",
    m: "threadReply",
    y: "threadResolve",
    d: "threadAbandon",
  } as const;
  if (!Object.hasOwn(commands, name)) {
    return undefined;
  }
  return commands[/* SAFETY: asserted as keyof typeof commands. */ name as keyof typeof commands];
}
