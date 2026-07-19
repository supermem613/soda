import type { ConfigKey } from "./schema.js";

export interface UndoRetention {
  maxEntries: number;
  maxBytes: number;
  minEntries: number;
}

export const DEFAULT_UNDO_RETENTION: UndoRetention = {
  maxEntries: 50,
  maxBytes: 1024 * 1024 * 1024,
  minEntries: 10,
};

export function undoRetentionFromConfig(get: (key: ConfigKey) => string | undefined): UndoRetention {
  return {
    maxEntries: positiveInteger(getConfigValue(get, "journal.undo.maxEntries")) ?? DEFAULT_UNDO_RETENTION.maxEntries,
    maxBytes: positiveInteger(getConfigValue(get, "journal.undo.maxBytes")) ?? DEFAULT_UNDO_RETENTION.maxBytes,
    minEntries: positiveInteger(getConfigValue(get, "journal.undo.minEntries")) ?? DEFAULT_UNDO_RETENTION.minEntries,
  };
}

function getConfigValue(get: (key: ConfigKey) => string | undefined, key: ConfigKey): string | undefined {
  try {
    return get(key);
  } catch {
    return undefined;
  }
}

function positiveInteger(value: string | undefined): number | undefined {
  if (value === undefined) {
    return undefined;
  }
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed <= 0) {
    return undefined;
  }
  return parsed;
}
