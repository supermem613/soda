import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  isRuntimeNumber
} from "./chunk-2XO6535U.js";

// src/cli/progress.ts
var DEFAULT_SPINNER_FRAMES = ["\u280B", "\u2819", "\u2839", "\u2838", "\u283C", "\u2834", "\u2826", "\u2827", "\u2807", "\u280F"];
var DEFAULT_SPINNER_INTERVAL_MS = 80;
function createProgressRenderer(options = {}) {
  const err = options.err ?? process.stderr;
  const isTTY = options.isTTY ?? false;
  const columns = options.columns;
  const now = options.now ?? (() => Date.now());
  const spinnerFrames = options.spinnerFrames ?? DEFAULT_SPINNER_FRAMES;
  const spinnerIntervalMs = options.spinnerIntervalMs ?? DEFAULT_SPINNER_INTERVAL_MS;
  const scheduleInterval = options.setInterval ?? ((callback, ms) => setInterval(callback, ms));
  const cancelInterval = options.clearInterval ?? ((timer) => clearInterval(
    /* SAFETY: asserted as ReturnType<typeof setInterval>. */
    timer
  ));
  const startTime = now();
  let lastNonTTYLine;
  let lastTTYEvent;
  let activeTTYLine = false;
  let spinnerTimer;
  function write(chunk) {
    err.write(chunk);
  }
  function formatLine(event, spinner, tty) {
    const prefixParts = [];
    if (tty) {
      prefixParts.push(spinner);
    }
    prefixParts.push(`sd ${event.command}`);
    prefixParts.push(event.message);
    const detailParts = [];
    if (isRuntimeNumber(event.fraction)) {
      detailParts.push(`${Math.round(clampFraction(event.fraction) * 100)}%`);
    }
    if (isRuntimeNumber(event.current) && isRuntimeNumber(event.total)) {
      detailParts.push(`${event.current}/${event.total}`);
    }
    if (isRuntimeNumber(event.attempt)) {
      detailParts.push(`attempt ${event.attempt}`);
    }
    const detailsText = detailParts.length > 0 ? ` (${detailParts.join(" \u2022 ")})` : "";
    return `${prefixParts.join(" ")}${detailsText}`;
  }
  function truncateLine(line) {
    if (!isRuntimeNumber(columns) || columns <= 0 || line.length <= columns) {
      return line;
    }
    return `${line.slice(0, columns - 1)}\u2026`;
  }
  function getSpinnerFrame() {
    if (spinnerFrames.length === 0) {
      return "";
    }
    if (spinnerIntervalMs <= 0) {
      return spinnerFrames[0];
    }
    const frameIndex = Math.floor((now() - startTime) / spinnerIntervalMs) % spinnerFrames.length;
    return spinnerFrames[frameIndex];
  }
  function renderTTYEvent(event) {
    const spinner = getSpinnerFrame();
    const line = truncateLine(formatLine(event, spinner, isTTY));
    activeTTYLine = true;
    write("\r\x1B[2K");
    write(line);
  }
  function stopSpinner() {
    if (spinnerTimer) {
      cancelInterval(spinnerTimer);
      spinnerTimer = void 0;
    }
    lastTTYEvent = void 0;
  }
  function startSpinner() {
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
  function emit(event) {
    const spinner = getSpinnerFrame();
    const line = truncateLine(formatLine(event, spinner, isTTY));
    if (!isTTY) {
      if (line === lastNonTTYLine) {
        return;
      }
      lastNonTTYLine = line;
      write(`${line}
`);
      return;
    }
    lastTTYEvent = event;
    renderTTYEvent(event);
    startSpinner();
  }
  function done() {
    stopSpinner();
    if (!activeTTYLine) {
      return;
    }
    write("\n");
    activeTTYLine = false;
  }
  function clear() {
    stopSpinner();
    if (!activeTTYLine) {
      return;
    }
    write("\r\x1B[2K");
    activeTTYLine = false;
  }
  return {
    emit,
    done,
    render(event) {
      emit(event);
    },
    clear() {
      clear();
    },
    dispose() {
      done();
    }
  };
}
function clampFraction(value) {
  if (!Number.isFinite(value)) {
    return 0;
  }
  return Math.min(1, Math.max(0, value));
}

export {
  createProgressRenderer
};
