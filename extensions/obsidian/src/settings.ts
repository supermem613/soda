export interface SodaObsidianSettings {
  sdPath: string;
  submitDescription: string;
  submitIntervalMinutes: number;
  syncIntervalMinutes: number;
}

export interface AutomationState {
  lastSubmitSuccess?: number;
  lastSyncSuccess?: number;
}

export interface SodaObsidianData {
  settings: SodaObsidianSettings;
  automation: AutomationState;
}

export const DEFAULT_SETTINGS: SodaObsidianSettings = {
  sdPath: "sd",
  submitDescription: "Soda for Obsidian checkpoint",
  submitIntervalMinutes: 5,
  syncIntervalMinutes: 10,
};
