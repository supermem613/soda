import {
  App,
  Plugin,
  PluginSettingTab,
  Setting,
} from "obsidian";
import type { SodaObsidianSettings } from "../settings.ts";

export class SodaSettingsTab extends PluginSettingTab {
  constructor(
    app: App,
    plugin: Plugin,
    private readonly settings: SodaObsidianSettings,
    private readonly save: (settings: SodaObsidianSettings) => Promise<void>,
  ) {
    super(app, plugin);
  }

  display(): void {
    this.containerEl.empty();
    new Setting(this.containerEl)
      .setName("sd path")
      .setDesc("Use sd or the full path to the installed executable.")
      .addText((text) =>
        text.setValue(this.settings.sdPath).onChange(async (value) => {
          this.settings.sdPath = value.trim() || "sd";
          await this.save(this.settings);
        }),
      );
    new Setting(this.containerEl)
      .setName("Submit description")
      .setDesc("Description used by manual and automatic submits.")
      .addText((text) =>
        text
          .setValue(this.settings.submitDescription)
          .onChange(async (value) => {
            this.settings.submitDescription = value;
            await this.save(this.settings);
          }),
      );
    this.addCadence(
      "Submit interval (minutes)",
      "Run automatic submit on this cadence. Use 0 to disable it.",
      "submitIntervalMinutes",
    );
    this.addCadence(
      "Sync interval (minutes)",
      "Run automatic sync on this cadence. Use 0 to disable it.",
      "syncIntervalMinutes",
    );
  }

  private addCadence(
    name: string,
    description: string,
    key: "submitIntervalMinutes" | "syncIntervalMinutes",
  ): void {
    new Setting(this.containerEl)
      .setName(name)
      .setDesc(description)
      .addText((text) => {
        text.inputEl.type = "number";
        text.inputEl.min = "0";
        text.inputEl.step = "any";
        text.setValue(String(this.settings[key])).onChange(async (value) => {
          const minutes = Number(value);
          if (!Number.isFinite(minutes) || minutes < 0) {
            text.inputEl.setCustomValidity("Enter zero or a positive number.");
            return;
          }
          text.inputEl.setCustomValidity("");
          this.settings[key] = minutes;
          await this.save(this.settings);
        });
      });
  }
}
