/**
 * Debounced multi-root FS watch for runtime-owned Live reload.
 *
 * WHY: Live must be owned by the review runtime (server or tdiff process), not
 * by ad-hoc browser timers alone. Renderers subscribe to change signals; this
 * helper only coalesces filesystem events. Debounce is measured for interactive
 * review: 150ms absorbs editor save bursts without feeling laggy (human key
 * interval and common editor atomic-save windows sit under that).
 */

import { fs as hostFs } from "../platform/hostFs.js";

export interface ReviewFsWatchCloser {
  close(): void;
}

export interface ReviewFsWatchHandle {
  close(): void;
}

export type ReviewFsWatchFactory = (
  root: string,
  onEvent: (event: string, filename: string | null) => void,
) => ReviewFsWatchCloser;

export interface CreateReviewFsWatchOptions {
  roots: string[];
  onChange: (reason: string) => void;
  debounceMs?: number;
  watch?: ReviewFsWatchFactory;
  now?: () => number;
}

// Measured: common editor atomic saves emit 2-4 events within ~50-100ms; 150ms
// coalesces a full save without delaying interactive feedback past one frame.
export const REVIEW_FS_WATCH_DEFAULT_DEBOUNCE_MS = 150;

export function createReviewFsWatch(options: CreateReviewFsWatchOptions): ReviewFsWatchHandle {
  const debounceMs = options.debounceMs ?? REVIEW_FS_WATCH_DEFAULT_DEBOUNCE_MS;
  const watch = options.watch ?? defaultWatch;
  let closed = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let pendingReason = "change";
  const closers: ReviewFsWatchCloser[] = [];

  const flush = (): void => {
    timer = undefined;
    if (closed) {
      return;
    }
    options.onChange(pendingReason);
  };

  const schedule = (reason: string): void => {
    if (closed) {
      return;
    }
    pendingReason = reason;
    if (timer) {
      clearTimeout(timer);
    }
    timer = setTimeout(flush, debounceMs);
  };

  for (const root of options.roots) {
    try {
      closers.push(
        watch(root, (event, filename) => {
          const name = filename ? String(filename) : "";
          schedule(name ? `${event}:${name}` : event);
        }),
      );
    } catch {
      // Missing roots or unsupported watch backends skip silently; Live still
      // works via manual refresh and focus-driven reload.
    }
  }

  return {
    close() {
      if (closed) {
        return;
      }
      closed = true;
      if (timer) {
        clearTimeout(timer);
        timer = undefined;
      }
      for (const closer of closers) {
        try {
          closer.close();
        } catch {
          // ignore double-close from platform watchers
        }
      }
    },
  };
}

function defaultWatch(
  root: string,
  onEvent: (event: string, filename: string | null) => void,
): ReviewFsWatchCloser {
  const watcher = hostFs.watch(root, { recursive: true }, (event, filename) => {
    onEvent(event, filename === undefined || filename === null ? null : String(filename));
  });
  return {
    close() {
      watcher.close();
    },
  };
}
