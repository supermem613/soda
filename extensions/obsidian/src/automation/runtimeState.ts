const STORAGE_KEY_PREFIX = "soda-for-obsidian:lastSyncSuccess:";

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export interface RuntimeStateStore {
  readLastSyncSuccess(vaultKey: string): number | undefined;
  writeLastSyncSuccess(vaultKey: string, timestamp: number): void;
}

function defaultStorage(): StorageLike | undefined {
  try {
    // Use window.localStorage in the Obsidian Electron renderer and avoid
    // touching Node's experimental globalThis.localStorage getter in tests.
    const hostWindow = (globalThis as { window?: { localStorage?: StorageLike } })
      .window;
    const candidate = hostWindow?.localStorage;
    if (
      candidate &&
      typeof candidate.getItem === "function" &&
      typeof candidate.setItem === "function"
    ) {
      return candidate;
    }
  } catch {
    return undefined;
  }
  return undefined;
}

// Keep runtime sync timestamps in machine-local storage instead of Obsidian
// saveData() so successful syncs never dirty tracked vault data.json.
export function createRuntimeStateStore(
  storage?: StorageLike,
): RuntimeStateStore {
  const resolveStorage = () => storage ?? defaultStorage();

  return {
    readLastSyncSuccess(vaultKey: string): number | undefined {
      const target = resolveStorage();
      if (!target) return undefined;
      try {
        const raw = target.getItem(`${STORAGE_KEY_PREFIX}${vaultKey}`);
        if (raw === null || raw.trim() === "") return undefined;
        const parsed = Number(raw);
        return Number.isFinite(parsed) && parsed >= 0 ? parsed : undefined;
      } catch {
        return undefined;
      }
    },

    writeLastSyncSuccess(vaultKey: string, timestamp: number): void {
      const target = resolveStorage();
      if (!target) return;
      try {
        target.setItem(`${STORAGE_KEY_PREFIX}${vaultKey}`, String(timestamp));
      } catch {
        // In-memory AutomationState stays authoritative when storage fails.
      }
    },
  };
}
