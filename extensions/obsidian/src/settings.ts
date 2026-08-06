export interface SodaObsidianSettings {
  sdPath: string;
  submitDescription: string;
  syncIntervalMinutes: number;
}

export interface AutomationState {
  lastSyncSuccess?: number;
}

export interface SodaObsidianData {
  settings: SodaObsidianSettings;
  automation: AutomationState;
}

export const DEFAULT_SETTINGS: SodaObsidianSettings = {
  sdPath: "sd",
  submitDescription: "Soda for Obsidian checkpoint",
  syncIntervalMinutes: 5,
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function cadence(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0
    ? value
    : undefined;
}

function timestamp(value: unknown): number | undefined {
  return typeof value === "number" && Number.isFinite(value) && value >= 0
    ? value
    : undefined;
}

export function normalizePersistedData(raw: unknown): SodaObsidianData {
  const root = isRecord(raw) ? raw : {};
  const settings = isRecord(root.settings) ? root.settings : root;
  const automation = isRecord(root.automation) ? root.automation : root;
  const persistedCadence = [
    cadence(settings.submitIntervalMinutes),
    cadence(settings.syncIntervalMinutes),
  ].filter((value): value is number => value !== undefined);
  const positiveCadence = persistedCadence.filter((value) => value > 0);
  const syncIntervalMinutes = positiveCadence.length > 0
    ? Math.min(...positiveCadence)
    : persistedCadence.length > 0
      ? 0
      : DEFAULT_SETTINGS.syncIntervalMinutes;
  return {
    settings: {
      sdPath: typeof settings.sdPath === "string"
        ? settings.sdPath
        : DEFAULT_SETTINGS.sdPath,
      submitDescription: typeof settings.submitDescription === "string"
        ? settings.submitDescription
        : DEFAULT_SETTINGS.submitDescription,
      syncIntervalMinutes,
    },
    automation: {
      lastSyncSuccess: timestamp(automation.lastSyncSuccess)
        ?? timestamp(automation.lastSubmitSuccess),
    },
  };
}
