export type ProgressPhase = "fetch" | "classify" | "merge" | "push" | "retry" | "worktree";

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

export function createProgressRenderer(options: ProgressRendererOptions = {}): ProgressRenderer {
  const err = options.err ?? process.stderr;
  const isTTY = options.isTTY ?? false;
  const columns = options.columns;
  const now = options.now ?? (() => Date.now());
  const spinnerFrames = options.spinnerFrames ?? DEFAULT_SPINNER_FRAMES;
  const spinnerIntervalMs = options.spinnerIntervalMs ?? DEFAULT_SPINNER_INTERVAL_MS;
  const startTime = now();

  let lastNonTTYLine: string | undefined;
  let activeTTYLine = false;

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
    if (typeof event.fraction === "number") {
      detailParts.push(`${Math.round(clampFraction(event.fraction) * 100)}%`);
    }
    if (typeof event.current === "number" && typeof event.total === "number") {
      detailParts.push(`${event.current}/${event.total}`);
    }
    if (typeof event.attempt === "number") {
      detailParts.push(`attempt ${event.attempt}`);
    }

    const detailsText = detailParts.length > 0 ? ` (${detailParts.join(" • ")})` : "";
    return `${prefixParts.join(" ")}${detailsText}`;
  }

  function truncateLine(line: string): string {
    if (typeof columns !== "number" || columns <= 0 || line.length <= columns) {
      return line;
    }
    return `${line.slice(0, columns - 1)}…`;
  }

  function getSpinnerFrame(): string {
    const frameIndex = Math.floor((now() - startTime) / spinnerIntervalMs) % spinnerFrames.length;
    return spinnerFrames[frameIndex];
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

    activeTTYLine = true;
    write("\r\x1b[2K");
    write(line);
  }

  function done(): void {
    if (!activeTTYLine) {
      return;
    }
    write("\n");
    activeTTYLine = false;
  }

  function clear(): void {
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
