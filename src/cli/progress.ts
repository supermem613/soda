import { isRuntimeNumber } from "../domain/runtime-type.js";
export type ProgressPhase = "fetch" | "classify" | "merge" | "push" | "retry" | "worktree" | "scan" | "cleanup" | "install" | "build" | "restore";

export interface ProgressEvent {
  command: string;
  phase: ProgressPhase;
  message: string;
  fraction?: number;
  current?: number;
  total?: number;
  attempt?: number;
}

export interface ProgressRendererOptions {
  err?: { write(chunk: string): void | boolean };
  isTTY?: boolean;
  columns?: number;
  spinnerFrames?: readonly string[];
  spinnerIntervalMs?: number;
  now?: () => number;
  setInterval?: (callback: () => void, ms: number) => ProgressTimer;
  clearInterval?: (timer: ProgressTimer) => void;
}

export interface ProgressRenderer {
  emit(event: ProgressEvent): void;
  done(): void;
  render?(event: ProgressEvent): void;
  clear?(): void;
  dispose?(): void;
}

const DEFAULT_SPINNER_FRAMES = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const DEFAULT_SPINNER_INTERVAL_MS = 80;

interface ProgressTimer {
  unref?(): void;
}

export function createProgressRenderer(options: ProgressRendererOptions = {}): ProgressRenderer {
  const err = options.err ?? process.stderr;
  const isTTY = options.isTTY ?? false;
  const columns = options.columns;
  const now = options.now ?? (() => Date.now());
  const spinnerFrames = options.spinnerFrames ?? DEFAULT_SPINNER_FRAMES;
  const spinnerIntervalMs = options.spinnerIntervalMs ?? DEFAULT_SPINNER_INTERVAL_MS;
  const scheduleInterval = options.setInterval ?? ((callback: () => void, ms: number) => setInterval(callback, ms));
  const cancelInterval =
    options.clearInterval ?? ((timer: ProgressTimer) => clearInterval(/* SAFETY: asserted as ReturnType<typeof setInterval>. */ timer as ReturnType<typeof setInterval>));
  const startTime = now();

  let lastNonTTYLine: string | undefined;
  let lastTTYEvent: ProgressEvent | undefined;
  let activeTTYLine = false;
  let spinnerTimer: ProgressTimer | undefined;

  function write(chunk: string): void {
    err.write(chunk);
  }

  function formatLine(event: ProgressEvent, spinner: string, tty: boolean): string {
    const prefixParts: string[] = [];
    if (tty) {
      prefixParts.push(spinner);
    }
    prefixParts.push(`sd ${event.command}`);
    prefixParts.push(event.message);

    const detailParts: string[] = [];
    if (isRuntimeNumber(event.fraction)) {
      detailParts.push(`${Math.round(clampFraction(event.fraction) * 100)}%`);
    }
    if (isRuntimeNumber(event.current) && isRuntimeNumber(event.total)) {
      detailParts.push(`${event.current}/${event.total}`);
    }
    if (isRuntimeNumber(event.attempt)) {
      detailParts.push(`attempt ${event.attempt}`);
    }

    const detailsText = detailParts.length > 0 ? ` (${detailParts.join(" • ")})` : "";
    return `${prefixParts.join(" ")}${detailsText}`;
  }

  function truncateLine(line: string): string {
    if (!isRuntimeNumber(columns) || columns <= 0 || line.length <= columns) {
      return line;
    }
    return `${line.slice(0, columns - 1)}…`;
  }

  function getSpinnerFrame(): string {
    if (spinnerFrames.length === 0) {
      return "";
    }
    if (spinnerIntervalMs <= 0) {
      return spinnerFrames[0];
    }
    const frameIndex = Math.floor((now() - startTime) / spinnerIntervalMs) % spinnerFrames.length;
    return spinnerFrames[frameIndex];
  }

  function renderTTYEvent(event: ProgressEvent): void {
    const spinner = getSpinnerFrame();
    const line = truncateLine(formatLine(event, spinner, isTTY));

    activeTTYLine = true;
    write("\r\x1b[2K");
    write(line);
  }

  function stopSpinner(): void {
    if (spinnerTimer) {
      cancelInterval(spinnerTimer);
      spinnerTimer = undefined;
    }
    lastTTYEvent = undefined;
  }

  function startSpinner(): void {
    if (spinnerTimer || spinnerFrames.length <= 1 || spinnerIntervalMs <= 0) {
      return;
    }
    spinnerTimer = scheduleInterval(() => {
      if (lastTTYEvent) {
        renderTTYEvent(lastTTYEvent);
      }
    }, spinnerIntervalMs);
    spinnerTimer.unref?.();
  }

  function emit(event: ProgressEvent): void {
    const spinner = getSpinnerFrame();
    const line = truncateLine(formatLine(event, spinner, isTTY));

    if (!isTTY) {
      if (line === lastNonTTYLine) {
        return;
      }
      lastNonTTYLine = line;
      write(`${line}\n`);
      return;
    }

    lastTTYEvent = event;
    renderTTYEvent(event);
    startSpinner();
  }

  function done(): void {
    stopSpinner();
    if (!activeTTYLine) {
      return;
    }
    write("\n");
    activeTTYLine = false;
  }

  function clear(): void {
    stopSpinner();
    if (!activeTTYLine) {
      return;
    }
    write("\r\x1b[2K");
    activeTTYLine = false;
  }

  return {
    emit,
    done,
    render(event: ProgressEvent): void {
      emit(event);
    },
    clear(): void {
      clear();
    },
    dispose(): void {
      done();
    },
  };
}

function clampFraction(value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.min(1, Math.max(0, value));
}
