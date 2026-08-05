import {
  FileSystemAdapter,
  Notice,
  Plugin,
} from "obsidian";
import { createAutomationScheduler } from "./automation/scheduler.ts";
import { createCoordinator, type RunRequest } from "./operations/coordinator.ts";
import { createSdClient } from "./sd/client.ts";
import {
  DEFAULT_SETTINGS,
  type AutomationState,
  type SodaObsidianData,
  type SodaObsidianSettings,
} from "./settings.ts";
import { SodaSettingsTab } from "./ui/settingsTab.ts";
import { StatusView, type StatusSnapshot } from "./ui/statusView.ts";

export default class SodaForObsidianPlugin extends Plugin {
  private settings: SodaObsidianSettings = { ...DEFAULT_SETTINGS };
  private automation: AutomationState = {};
  private coordinator?: ReturnType<typeof createCoordinator>;
  private scheduler?: ReturnType<typeof createAutomationScheduler>;
  private statusView?: StatusView;
  private status: StatusSnapshot = {};

  async onload(): Promise<void> {
    const loaded = await this.loadData() as
      | Partial<SodaObsidianData & SodaObsidianSettings>
      | null;
    const savedSettings = loaded?.settings ?? loaded ?? {};
    this.settings = {
      sdPath: typeof savedSettings.sdPath === "string"
        ? savedSettings.sdPath
        : DEFAULT_SETTINGS.sdPath,
      submitDescription: typeof savedSettings.submitDescription === "string"
        ? savedSettings.submitDescription
        : DEFAULT_SETTINGS.submitDescription,
      submitIntervalMinutes: this.cadence(
        savedSettings.submitIntervalMinutes,
        DEFAULT_SETTINGS.submitIntervalMinutes,
      ),
      syncIntervalMinutes: this.cadence(
        savedSettings.syncIntervalMinutes,
        DEFAULT_SETTINGS.syncIntervalMinutes,
      ),
    };
    this.automation = {
      lastSubmitSuccess: this.timestamp(loaded?.automation?.lastSubmitSuccess),
      lastSyncSuccess: this.timestamp(loaded?.automation?.lastSyncSuccess),
    };
    this.status = {
      lastSubmit: this.formatTimestamp(this.automation.lastSubmitSuccess),
      lastSync: this.formatTimestamp(this.automation.lastSyncSuccess),
    };
    this.statusView = new StatusView(this.addStatusBarItem(), (kind) => {
      this.coordinator?.resume(kind);
      this.scheduler?.reschedule();
      this.refreshStatus(`Resumed ${kind} automation.`);
    });
    this.initializeRuntime();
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
    this.scheduler?.dispose();
    this.coordinator?.dispose();
    this.statusView?.dispose();
  }

  private initializeRuntime(): void {
    this.scheduler?.dispose();
    this.coordinator?.dispose();
    const adapter = this.app.vault.adapter;
    if (!(adapter instanceof FileSystemAdapter)) {
      this.scheduler = undefined;
      this.coordinator = undefined;
      this.refreshStatus("Soda requires a desktop file-system vault.");
      return;
    }
    const client = createSdClient({
      cwd: adapter.getBasePath(),
      executable: this.settings.sdPath,
    });
    this.coordinator = createCoordinator({ client });
    this.scheduler = createAutomationScheduler({
      settings: () => this.settings,
      state: () => this.automation,
      isPaused: (kind) => this.coordinator?.isPaused(kind) ?? true,
      run: (request) => this.coordinator!.runOnce(request),
      onStart: (request) => {
        this.refreshStatus(`${this.label(request)} started.`);
      },
      onComplete: async (request, result, completedAt) => {
        await this.finishRun(request, result, completedAt, false);
      },
      onError: (error) => {
        this.reportError(error);
      },
    });
    this.scheduler.start();
  }

  private registerCommands(): void {
    this.addCommand({
      id: "soda-obsidian:submit-now",
      name: "Submit now",
      callback: () =>
        void this.run({
          submit: true,
          sync: false,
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
    const label = this.label(request);
    this.refreshStatus(`${label} started.`);
    new Notice(`${label} started.`);
    try {
      const result = await this.coordinator.runOnce(request);
      await this.finishRun(request, result, Date.now(), true);
    } catch (error) {
      this.reportError(error);
    }
  }

  private async runDiagnostics(): Promise<void> {
    if (!this.coordinator) {
      new Notice("Soda is unavailable for this vault.");
      return;
    }
    this.refreshStatus("Soda diagnostics started.");
    new Notice("Soda diagnostics started.");
    try {
      const report = await this.coordinator.diagnostics();
      this.refreshStatus(
        report.capabilityOk
          ? `Diagnostics passed for ${report.executable}.`
          : report.capabilityFailure?.message ?? "Diagnostics failed.",
      );
      new Notice(JSON.stringify(report, null, 2));
    } catch (error) {
      this.reportError(error);
    }
  }

  private async updateSettings(
    settings: SodaObsidianSettings,
  ): Promise<void> {
    this.settings = { ...settings };
    await this.persist();
    this.initializeRuntime();
    this.refreshStatus("Soda settings saved.");
  }

  private async finishRun(
    request: RunRequest,
    result: Awaited<ReturnType<NonNullable<typeof this.coordinator>["runOnce"]>>,
    completedAt: number,
    notify: boolean,
  ): Promise<void> {
    if (result.ok) {
      if (request.submit) {
        this.automation.lastSubmitSuccess = completedAt;
        this.status.lastSubmit = this.formatTimestamp(completedAt);
      }
      if (request.sync) {
        this.automation.lastSyncSuccess = completedAt;
        this.status.lastSync = this.formatTimestamp(completedAt);
      }
      await this.persist();
      this.scheduler?.reschedule();
    }
    const message = result.failure?.message ?? result.outcome;
    this.refreshStatus(message);
    if (notify || !result.ok) new Notice(message);
  }

  private async persist(): Promise<void> {
    const data: SodaObsidianData = {
      settings: this.settings,
      automation: this.automation,
    };
    await this.saveData(data);
  }

  private reportError(error: unknown): void {
    const message = error instanceof Error ? error.message : String(error);
    this.refreshStatus(`Soda failed: ${message}`);
    new Notice(`Soda failed: ${message}`);
  }

  private label(request: RunRequest): string {
    if (request.submit && request.sync) return "Soda submit and sync";
    return request.submit ? "Soda submit" : "Soda sync";
  }

  private cadence(value: unknown, fallback: number): number {
    return typeof value === "number" && Number.isFinite(value) && value >= 0
      ? value
      : fallback;
  }

  private timestamp(value: unknown): number | undefined {
    return typeof value === "number" && Number.isFinite(value) && value >= 0
      ? value
      : undefined;
  }

  private formatTimestamp(value: number | undefined): string | undefined {
    return value === undefined ? undefined : new Date(value).toLocaleString();
  }

  private refreshStatus(outcome: string): void {
    this.status = {
      ...this.status,
      outcome,
      submitPause: this.coordinator?.pauseReason("submit"),
      syncPause: this.coordinator?.pauseReason("sync"),
      nextSubmit: this.nextRun("submit"),
      nextSync: this.nextRun("sync"),
    };
    this.statusView?.render(this.status);
  }

  private nextRun(kind: "submit" | "sync"): string | undefined {
    const dueAt = this.scheduler?.nextDueAt(kind);
    return dueAt === undefined ? undefined : new Date(dueAt).toLocaleString();
  }
}
