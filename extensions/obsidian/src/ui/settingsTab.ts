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
      .setDesc("Description used by Submit now.")
      .addText((text) =>
        text
          .setValue(this.settings.submitDescription)
          .onChange(async (value) => {
            this.settings.submitDescription = value;
            await this.save(this.settings);
          }),
      );
    new Setting(this.containerEl)
      .setName("Observe only")
      .setDesc("Report intended submit and sync actions without mutating the vault.")
      .addToggle((toggle) =>
        toggle.setValue(this.settings.observeOnly).onChange(async (value) => {
          this.settings.observeOnly = value;
          await this.save(this.settings);
        }),
      );
  }
}
