import {
  FileSystemAdapter,
  Menu,
  Notice,
  Plugin,
} from "obsidian";
import { createRuntimeStateStore } from "./automation/runtimeState.ts";
import { createAutomationScheduler } from "./automation/scheduler.ts";
import {
  createCoordinator,
  type AutomationKind,
  type RunRequest,
} from "./operations/coordinator.ts";
import { createSdClient } from "./sd/client.ts";
import {
  DEFAULT_SETTINGS,
  normalizePersistedData,
  type AutomationState,
  type SodaObsidianSettings,
} from "./settings.ts";
import { SodaSettingsTab } from "./ui/settingsTab.ts";
import { StatusView, type StatusSnapshot } from "./ui/statusView.ts";

export default class SodaForObsidianPlugin extends Plugin {
  private settings: SodaObsidianSettings = { ...DEFAULT_SETTINGS };
  private automation: AutomationState = {};
  private readonly runtimeState = createRuntimeStateStore();
  private vaultKey?: string;
  private activeRuns = 0;
  private runtimeEpoch = 0;
  private coordinator?: ReturnType<typeof createCoordinator>;
  private scheduler?: ReturnType<typeof createAutomationScheduler>;
  private statusView?: StatusView;
  private status: StatusSnapshot = {};

  async onload(): Promise<void> {
    const normalized = normalizePersistedData(await this.loadData());
    this.settings = normalized.settings;
    const adapter = this.app.vault.adapter;
    this.vaultKey = adapter instanceof FileSystemAdapter
      ? adapter.getBasePath()
      : undefined;
    const storedLastSync = this.vaultKey
      ? this.runtimeState.readLastSyncSuccess(this.vaultKey)
      : undefined;
    const legacyLastSync = normalized.automation.lastSyncSuccess;
    const lastSyncSuccess =
      storedLastSync !== undefined && legacyLastSync !== undefined
        ? Math.max(storedLastSync, legacyLastSync)
        : storedLastSync ?? legacyLastSync;
    this.automation = { lastSyncSuccess };
    // Persist any migrated legacy timestamp into machine-local storage immediately
    // so saving settings before the first sync does not lose overdue catch-up.
    if (
      this.vaultKey &&
      lastSyncSuccess !== undefined &&
      storedLastSync !== lastSyncSuccess
    ) {
      this.runtimeState.writeLastSyncSuccess(this.vaultKey, lastSyncSuccess);
    }
    this.statusView = new StatusView(
      this.addStatusBarItem(),
      {
        pause: (kind) => this.pauseAutomation(kind),
        resume: (kind) => this.resumeAutomation(kind),
        retry: (kind) => this.retryAutomation(kind),
        openMenu: (event) => this.openStatusMenu(event),
      },
      document,
    );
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
    this.runtimeEpoch += 1;
    this.activeRuns = 0;
    this.scheduler?.dispose();
    this.scheduler = undefined;
    this.coordinator?.dispose();
    this.coordinator = undefined;
    this.statusView?.dispose();
    this.statusView = undefined;
  }

  private initializeRuntime(): void {
    const epoch = ++this.runtimeEpoch;
    this.scheduler?.dispose();
    this.coordinator?.dispose();
    this.activeRuns = 0;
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
    const coordinator = createCoordinator({ client });
    this.coordinator = coordinator;
    this.scheduler = createAutomationScheduler({
      settings: () => this.settings,
      state: () => this.automation,
      isPaused: () => coordinator.isPaused(),
      run: (request) => coordinator.runOnce(request),
      onStart: (request) => {
        if (epoch !== this.runtimeEpoch) return;
        this.activeRuns += 1;
        this.refreshStatus(`${this.label(request)} started.`);
      },
      onComplete: (_request, result, completedAt) => {
        if (epoch !== this.runtimeEpoch) return;
        this.activeRuns = Math.max(0, this.activeRuns - 1);
        this.finishRun(result, completedAt, false);
      },
      onError: (error) => {
        if (epoch !== this.runtimeEpoch) return;
        this.activeRuns = Math.max(0, this.activeRuns - 1);
        this.reportError(error);
      },
    });
    this.scheduler.start();
  }

  private pauseAutomation(kind: AutomationKind): void {
    this.coordinator?.pause(kind);
    this.scheduler?.reschedule();
    this.refreshStatus(`Paused ${kind} automation.`);
  }

  private resumeAutomation(kind: AutomationKind): void {
    this.coordinator?.resume(kind);
    this.scheduler?.reschedule();
    this.refreshStatus(`Resumed ${kind} automation.`);
  }

  private retryAutomation(kind: AutomationKind): void {
    this.coordinator?.resume(kind);
    this.scheduler?.reschedule();
    this.refreshStatus(`Retrying ${kind} automation.`);
    void this.run({
      submit: true,
      sync: true,
      description: this.settings.submitDescription,
    });
  }

  private openStatusMenu(event: MouseEvent): void {
    const menu = new Menu();
    menu.addItem((item) =>
      item
        .setTitle("Submit and sync now")
        .setIcon("refresh-cw")
        .onClick(() => {
          void this.run({
            submit: true,
            sync: true,
            description: this.settings.submitDescription,
            force: true,
          });
        }),
    );
    menu.addItem((item) =>
      item
        .setTitle("Submit now")
        .setIcon("upload")
        .onClick(() => {
          void this.run({
            submit: true,
            sync: false,
            description: this.settings.submitDescription,
            force: true,
          });
        }),
    );
    const pause = this.coordinator?.pauseSnapshot();
    if (pause?.paused) {
      menu.addSeparator();
      if (pause.source === "failure") {
        menu.addItem((item) =>
          item
            .setTitle("Retry sync")
            .setIcon("rotate-cw")
            .onClick(() => this.retryAutomation("sync")),
        );
      } else {
        menu.addItem((item) =>
          item
            .setTitle("Resume sync")
            .setIcon("play")
            .onClick(() => this.resumeAutomation("sync")),
        );
      }
    } else if (this.coordinator && this.settings.syncIntervalMinutes > 0) {
      menu.addSeparator();
      menu.addItem((item) =>
        item
          .setTitle("Pause sync")
          .setIcon("pause")
          .onClick(() => this.pauseAutomation("sync")),
      );
    }
    menu.showAtMouseEvent(event);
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
    const coordinator = this.coordinator;
    if (!coordinator) {
      new Notice("Soda is unavailable for this vault.");
      return;
    }
    const epoch = this.runtimeEpoch;
    const label = this.label(request);
    this.activeRuns += 1;
    this.refreshStatus(`${label} started.`);
    new Notice(`${label} started.`);
    let result: Awaited<ReturnType<typeof coordinator.runOnce>>;
    try {
      result = await coordinator.runOnce(request);
    } catch (error) {
      if (epoch !== this.runtimeEpoch) return;
      this.activeRuns = Math.max(0, this.activeRuns - 1);
      this.reportError(error);
      return;
    }
    if (epoch !== this.runtimeEpoch) return;
    this.activeRuns = Math.max(0, this.activeRuns - 1);
    this.finishRun(result, Date.now(), true);
  }

  private async runDiagnostics(): Promise<void> {
    const coordinator = this.coordinator;
    if (!coordinator) {
      new Notice("Soda is unavailable for this vault.");
      return;
    }
    const epoch = this.runtimeEpoch;
    this.refreshStatus("Soda diagnostics started.");
    new Notice("Soda diagnostics started.");
    try {
      const report = await coordinator.diagnostics();
      if (epoch !== this.runtimeEpoch) return;
      this.refreshStatus(
        report.capabilityOk
          ? `Diagnostics passed for ${report.executable}.`
          : report.capabilityFailure?.message ?? "Diagnostics failed.",
      );
      new Notice(JSON.stringify(report, null, 2));
    } catch (error) {
      if (epoch !== this.runtimeEpoch) return;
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

  private finishRun(
    result: Awaited<ReturnType<NonNullable<typeof this.coordinator>["runOnce"]>>,
    completedAt: number,
    notify: boolean,
  ): void {
    const pauseTransition = this.coordinator?.consumePauseTransition();
    if (result.ok) {
      if (result.wouldRun.includes("sync")) {
        this.automation.lastSyncSuccess = completedAt;
        if (this.vaultKey) {
          this.runtimeState.writeLastSyncSuccess(this.vaultKey, completedAt);
        }
      }
      this.scheduler?.reschedule();
    }
    const message = result.failure?.message ?? result.outcome;
    this.refreshStatus(message);
    if (pauseTransition) new Notice(pauseTransition.reason);
    else if (notify) new Notice(message);
  }

  private async persist(): Promise<void> {
    await this.saveData({ settings: this.settings });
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

  private refreshStatus(outcome: string): void {
    this.status = {
      outcome,
      pause: this.coordinator?.pauseSnapshot(),
      nextSyncAt: this.nextRun("sync"),
      running: this.activeRuns > 0,
    };
    this.statusView?.render(this.status);
  }

  private nextRun(kind: "sync"): number | undefined {
    return this.scheduler?.nextDueAt(kind);
  }
}
