export interface SodaObsidianSettings {
  sdPath: string;
  submitDescription: string;
  observeOnly: boolean;
}

export const DEFAULT_SETTINGS: SodaObsidianSettings = {
  sdPath: "sd",
  submitDescription: "Soda for Obsidian checkpoint",
  observeOnly: true,
};
