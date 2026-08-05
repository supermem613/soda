import {
  FileSystemAdapter,
  Notice,
  Plugin,
} from "obsidian";
import { createCoordinator, type RunRequest } from "./operations/coordinator.ts";
import { createSdClient } from "./sd/client.ts";
import {
  DEFAULT_SETTINGS,
  type SodaObsidianSettings,
} from "./settings.ts";
import { SodaSettingsTab } from "./ui/settingsTab.ts";
import { StatusView, type StatusSnapshot } from "./ui/statusView.ts";

export default class SodaForObsidianPlugin extends Plugin {
  private settings: SodaObsidianSettings = { ...DEFAULT_SETTINGS };
  private coordinator?: ReturnType<typeof createCoordinator>;
  private statusView?: StatusView;
  private status: StatusSnapshot = {};

  async onload(): Promise<void> {
    this.settings = { ...DEFAULT_SETTINGS, ...(await this.loadData()) };
    this.statusView = new StatusView(this.addStatusBarItem(), (kind) => {
      this.coordinator?.resume(kind);
      this.refreshStatus(`Resumed ${kind} automation.`);
    });
    this.initializeCoordinator();
    this.addSettingTab(
      new SodaSettingsTab(
        this.app,
        this,
        this.settings,
        async (settings) => this.updateSettings(settings),
      ),
    );
    this.registerCommands();
    this.refreshStatus(`Soda for Obsidian ${this.manifest.version} loaded.`);
  }

  onunload(): void {
    this.coordinator?.dispose();
    this.statusView?.dispose();
  }

  private initializeCoordinator(): void {
    this.coordinator?.dispose();
    const adapter = this.app.vault.adapter;
    if (!(adapter instanceof FileSystemAdapter)) {
      this.coordinator = undefined;
      this.refreshStatus("Soda requires a desktop file-system vault.");
      return;
    }
    const client = createSdClient({
      cwd: adapter.getBasePath(),
      executable: this.settings.sdPath,
    });
    this.coordinator = createCoordinator({ client });
  }

  private registerCommands(): void {
    this.addCommand({
      id: "soda-obsidian:submit-now",
      name: "Submit now",
      callback: () =>
        void this.run({
          submit: true,
          sync: false,
          observeOnly: this.settings.observeOnly,
          description: this.settings.submitDescription,
        }),
    });
    this.addCommand({
      id: "soda-obsidian:sync-now",
      name: "Sync now",
      callback: () =>
        void this.run({
          submit: false,
          sync: true,
          observeOnly: this.settings.observeOnly,
          description: this.settings.submitDescription,
        }),
    });
    this.addCommand({
      id: "soda-obsidian:run-diagnostics",
      name: "Run diagnostics",
      callback: () => void this.runDiagnostics(),
    });
  }

  private async run(request: RunRequest): Promise<void> {
    if (!this.coordinator) {
      new Notice("Soda is unavailable for this vault.");
      return;
    }
    const result = await this.coordinator.runOnce(request);
    const now = new Date().toLocaleString();
    if (result.ok && result.outcome === "submitted") {
      this.status.lastSubmit = now;
    }
    if (result.ok && result.outcome === "synced") {
      if (request.submit) this.status.lastSubmit = now;
      this.status.lastSync = now;
    }
    this.refreshStatus(
      result.failure?.message ?? result.outcome,
    );
    new Notice(result.failure?.message ?? result.outcome);
  }

  private async runDiagnostics(): Promise<void> {
    if (!this.coordinator) {
      new Notice("Soda is unavailable for this vault.");
      return;
    }
    const report = await this.coordinator.diagnostics();
    this.refreshStatus(
      report.capabilityOk
        ? `Diagnostics passed for ${report.executable}.`
        : report.capabilityFailure?.message ?? "Diagnostics failed.",
    );
    new Notice(JSON.stringify(report, null, 2));
  }

  private async updateSettings(
    settings: SodaObsidianSettings,
  ): Promise<void> {
    this.settings = { ...settings };
    await this.saveData(this.settings);
    this.initializeCoordinator();
    this.refreshStatus("Soda settings saved.");
  }

  private refreshStatus(outcome: string): void {
    this.status = {
      ...this.status,
      outcome,
      submitPause: this.coordinator?.pauseReason("submit"),
      syncPause: this.coordinator?.pauseReason("sync"),
    };
    this.statusView?.render(this.status);
  }
}
