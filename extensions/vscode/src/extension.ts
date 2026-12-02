import * as cp from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";
import {
  chunkSpec,
  decodeMaterializedUriPath,
  encodeMaterializedUriPath,
  fileDiffFromStatus,
  findChunkAt as findCoreChunkAt,
  formatBinarySummary,
  formatSdFailure,
  groupChangelists,
  isChunkRecord,
  isFileDiffRecord,
  isMaterializedFileRecord,
  isPathInsideRoot,
  isSchemaSummary,
  isSodaIneligibleWorkspaceError,
  isStatusSnapshot,
  MaterializeCache,
  parseSdEnvelope,
  RefreshScheduler,
  sodaActionDecoration,
  type ChunkRecord,
  type FileDiffRecord,
  type MaterializedFileRecord,
  type SchemaSummary,
} from "./sodaCore.js";

const MINIMUM_SD_VERSION = "1.0.0";
const REQUIRED_COMMANDS = [
  "schema",
  "status",
  "chunks",
  "materialize",
  "chunk",
  "assign",
  "revert",
  "submit",
];
// Measured native sd status takes ~110ms and sd materialize ~100ms on this repo;
// 250ms coalesces multi-file save/watcher bursts without visible lag.
const REFRESH_DEBOUNCE_MS = 250;
// 30s bounds hung read/assign commands; 120s allows submit hooks and git commit work.
const SD_DEFAULT_TIMEOUT_MS = 30_000;
const SD_SUBMIT_TIMEOUT_MS = 120_000;
const IS_WINDOWS = process.platform === "win32";

interface CapabilityIssue {
  reason: "setup" | "missing" | "malformed" | "skewed";
  message: string;
  recovery: string;
}

interface SodaResourceState extends vscode.SourceControlResourceState {
  readonly sodaRepository: SodaRepository;
  readonly sodaRecord: FileDiffRecord;
}

type SodaTreeElement = RepositoryTreeElement | IssueTreeElement | LoadingTreeElement | ChangelistTreeElement | FileTreeElement;

interface RepositoryTreeElement {
  kind: "repository";
  repository: SodaRepository;
}

interface IssueTreeElement {
  kind: "issue";
  repository: SodaRepository;
  issue: CapabilityIssue;
}

interface LoadingTreeElement {
  kind: "loading";
  repository: SodaRepository;
  message: string;
}

interface ChangelistTreeElement {
  kind: "changelist";
  repository: SodaRepository;
  cl: string;
  files: FileDiffRecord[];
}

interface FileTreeElement {
  kind: "file";
  repository: SodaRepository;
  record: FileDiffRecord;
}

class SdClient implements vscode.Disposable {
  private readonly activeChildren = new Set<cp.ChildProcess>();
  private disposed = false;

  constructor(
    private readonly cwd: string,
    private readonly output: vscode.OutputChannel,
  ) {}

  async schemaSummary(): Promise<SchemaSummary> {
    const raw = await this.runRaw(["schema", "-s"], SD_DEFAULT_TIMEOUT_MS);
    const parsed: unknown = JSON.parse(raw);
    if (!isSchemaSummary(parsed)) {
      throw new Error("sd schema -s returned malformed output.");
    }
    return parsed;
  }

  async data(args: string[], timeoutMs = SD_DEFAULT_TIMEOUT_MS): Promise<unknown> {
    const raw = await this.runRaw(args, timeoutMs);
    const parsed = parseSdEnvelope(raw);
    if (!parsed.ok) {
      throw new Error(parsed.hint ? `${parsed.error} (${parsed.hint})` : parsed.error);
    }
    return parsed.data;
  }

  spawn(args: string[]): cp.ChildProcess {
    const executable = getSdPath();
    const command = createSdSpawnCommand(executable, args);
    this.output.appendLine(`> ${command.display}`);
    return cp.spawn(command.executable, command.args, {
      cwd: this.cwd,
      windowsHide: true,
    });
  }

  spawnDetached(args: string[]): void {
    const executable = getSdPath();
    const command = createSdSpawnCommand(executable, args);
    this.output.appendLine(`> ${command.display} (detached)`);
    const child = cp.spawn(command.executable, command.args, {
      cwd: this.cwd,
      detached: true,
      stdio: "ignore",
      windowsHide: true,
    });
    child.on("error", (error) => {
      void vscode.window.showErrorMessage(`Failed to launch ${command.display}: ${errorToMessage(error)}`);
    });
    child.unref();
  }

  dispose(): void {
    this.disposed = true;
    for (const child of this.activeChildren) {
      try {
        child.kill();
      } catch {
        // Ignore errors for processes that already exited.
      }
    }
    this.activeChildren.clear();
  }

  private runRaw(args: string[], timeoutMs: number): Promise<string> {
    if (this.disposed) {
      return Promise.reject(new Error("soda client was disposed."));
    }
    return new Promise((resolve, reject) => {
      const child = this.spawn(args);
      this.activeChildren.add(child);
      const stdout: Buffer[] = [];
      const stderr: Buffer[] = [];
      let settled = false;

      const finish = (fn: () => void) => {
        if (settled) {
          return;
        }
        settled = true;
        clearTimeout(timer);
        this.activeChildren.delete(child);
        fn();
      };

      const timer = setTimeout(() => {
        try {
          child.kill();
        } catch {
          // Ignore kill failures on timeout.
        }
        finish(() => reject(new Error(`sd ${args[0] ?? ""} timed out after ${Math.round(timeoutMs / 1000)}s.`)));
      }, timeoutMs);

      child.stdout?.on("data", (chunk: Buffer) => stdout.push(chunk));
      child.stderr?.on("data", (chunk: Buffer) => stderr.push(chunk));
      child.on("error", (error) => finish(() => reject(error)));
      child.on("close", (code) => {
        const out = Buffer.concat(stdout).toString("utf8");
        const err = Buffer.concat(stderr).toString("utf8");
        if (err.trim()) {
          this.output.appendLine(err.trim());
        }
        if (code === 0) {
          finish(() => resolve(out));
          return;
        }
        finish(() => reject(new Error(formatSdFailure(out, err, code))));
      });
    });
  }
}

class SodaDocumentProvider implements vscode.TextDocumentContentProvider, vscode.Disposable {
  private readonly repositories = new Map<string, SodaRepository>();
  private readonly trackedUris = new Map<string, Map<string, vscode.Uri>>();
  private readonly changeEmitter = new vscode.EventEmitter<vscode.Uri>();
  readonly onDidChange = this.changeEmitter.event;

  register(repository: SodaRepository): void {
    this.repositories.set(repository.id, repository);
  }

  unregister(repository: SodaRepository): void {
    this.repositories.delete(repository.id);
    this.trackedUris.delete(repository.id);
  }

  invalidateRepository(repositoryId: string): void {
    const tracked = this.trackedUris.get(repositoryId);
    if (!tracked || tracked.size === 0) {
      return;
    }
    const openKeys = new Set(vscode.workspace.textDocuments.map((doc) => doc.uri.toString()));
    for (const [key, uri] of [...tracked]) {
      if (openKeys.has(key)) {
        this.changeEmitter.fire(uri);
      } else {
        tracked.delete(key);
      }
    }
  }

  materializedUri(repository: SodaRepository, filePath: string, cl: string, side: "base" | "post"): vscode.Uri {
    return vscode.Uri.from({
      scheme: "soda-materialized",
      authority: repository.id,
      path: encodeMaterializedUriPath(filePath),
      query: new URLSearchParams({ cl, side }).toString(),
    });
  }

  emptyUri(repository: SodaRepository, filePath: string): vscode.Uri {
    return vscode.Uri.from({
      scheme: "soda-empty",
      authority: repository.id,
      path: encodeMaterializedUriPath(filePath),
    });
  }

  binarySummaryUri(repository: SodaRepository, filePath: string, cl: string): vscode.Uri {
    return vscode.Uri.from({
      scheme: "soda-binary-summary",
      authority: repository.id,
      path: encodeMaterializedUriPath(filePath),
      query: new URLSearchParams({ cl }).toString(),
    });
  }

  async provideTextDocumentContent(uri: vscode.Uri): Promise<string> {
    if (uri.scheme === "soda-empty") {
      return "";
    }

    const repository = this.repositories.get(uri.authority);
    if (!repository) {
      throw new Error(`Unknown soda repository ${uri.authority}.`);
    }

    this.trackUri(uri.authority, uri);
    const filePath = decodeMaterializedUriPath(uri.path);
    const params = new URLSearchParams(uri.query);
    const cl = params.get("cl") ?? "default";
    if (uri.scheme === "soda-binary-summary") {
      return formatBinarySummary(filePath, await repository.readMaterialized(filePath, cl));
    }

    const side = params.get("side");
    if (side !== "base" && side !== "post") {
      throw new Error("Malformed soda materialized document URI.");
    }
    const materialized = await repository.readMaterialized(filePath, cl);
    const content = side === "base" ? materialized.base : materialized.post;
    return content ?? "";
  }

  dispose(): void {
    this.repositories.clear();
    this.trackedUris.clear();
    this.changeEmitter.dispose();
  }

  private trackUri(repositoryId: string, uri: vscode.Uri): void {
    let tracked = this.trackedUris.get(repositoryId);
    if (!tracked) {
      tracked = new Map<string, vscode.Uri>();
      this.trackedUris.set(repositoryId, tracked);
    }
    tracked.set(uri.toString(), uri);
  }
}

class SodaTreeProvider implements vscode.TreeDataProvider<SodaTreeElement> {
  readonly onDidChangeTreeData: vscode.Event<SodaTreeElement | undefined | null | void>;

  constructor(
    private readonly repositories: readonly SodaRepository[],
    onDidRefresh: vscode.Event<void>,
  ) {
    this.onDidChangeTreeData = onDidRefresh;
  }

  getTreeItem(element: SodaTreeElement): vscode.TreeItem {
    if (element.kind === "repository") {
      const item = new vscode.TreeItem(element.repository.label, vscode.TreeItemCollapsibleState.Expanded);
      item.description = element.repository.rootPath;
      item.iconPath = new vscode.ThemeIcon("repo");
      item.contextValue = "soda.repository";
      return item;
    }

    if (element.kind === "issue") {
      const item = new vscode.TreeItem("Setup issue", vscode.TreeItemCollapsibleState.None);
      item.description = element.issue.message;
      item.tooltip = `${element.issue.message} ${element.issue.recovery}`;
      item.iconPath = new vscode.ThemeIcon("warning");
      item.command = {
        command: "soda.showOutput",
        title: "Show Soda Output",
      };
      item.contextValue = `soda.issue.${element.issue.reason}`;
      return item;
    }

    if (element.kind === "loading") {
      const item = new vscode.TreeItem(element.message, vscode.TreeItemCollapsibleState.None);
      item.iconPath = new vscode.ThemeIcon("loading~spin");
      item.contextValue = "soda.loading";
      return item;
    }

    if (element.kind === "changelist") {
      const item = new vscode.TreeItem(`${element.cl} (${element.files.length})`, vscode.TreeItemCollapsibleState.Expanded);
      item.contextValue = element.cl === "default" ? "soda.changelist.default" : "soda.changelist.named";
      item.iconPath = new vscode.ThemeIcon("source-control");
      return item;
    }

    const action = sodaActionDecoration(element.record.action);
    const item = new vscode.TreeItem(element.record.path, vscode.TreeItemCollapsibleState.None);
    const moveOrigin = element.record.action === "move" && element.record.oldPath !== element.record.path
      ? ` from ${element.record.oldPath}`
      : "";
    item.description = element.record.format === "status"
      ? `${action.label}${moveOrigin}`
      : `${action.label} +${element.record.additions} -${element.record.deletions}`;
    item.tooltip = moveOrigin
      ? `${element.record.path} (${action.label}${moveOrigin})`
      : `${element.record.path} (${action.label})`;
    item.iconPath = new vscode.ThemeIcon(action.icon, new vscode.ThemeColor(action.color));
    item.command = {
      command: "soda.openDiff",
      title: "Open Diff",
      arguments: [element.repository, element.record],
    };
    item.contextValue = `soda.file.${element.record.action}`;
    return item;
  }

  getChildren(element?: SodaTreeElement): SodaTreeElement[] {
    if (!element) {
      if (this.repositories.length === 0) {
        return [];
      }
      if (this.repositories.length === 1) {
        return this.repositories[0].changelistTreeElements();
      }
      return this.repositories.map((repository) => ({ kind: "repository", repository }));
    }

    if (element.kind === "repository") {
      return element.repository.changelistTreeElements();
    }

    if (element.kind === "issue" || element.kind === "loading") {
      return [];
    }

    if (element.kind === "changelist") {
      return element.files.map((record) => ({ kind: "file", repository: element.repository, record }));
    }

    return [];
  }
}

class SodaRepositoriesTreeProvider implements vscode.TreeDataProvider<RepositoryTreeElement> {
  readonly onDidChangeTreeData: vscode.Event<RepositoryTreeElement | undefined | null | void>;

  constructor(
    private readonly repositories: readonly SodaRepository[],
    onDidRefresh: vscode.Event<void>,
  ) {
    this.onDidChangeTreeData = onDidRefresh;
  }

  getTreeItem(element: RepositoryTreeElement): vscode.TreeItem {
    const item = new vscode.TreeItem(element.repository.label, vscode.TreeItemCollapsibleState.None);
    item.description = element.repository.isInitialLoading
      ? "loading…"
      : element.repository.isInactive
        ? "not a soda workspace"
        : `${element.repository.touchedFileCount} file(s)`;
    item.tooltip = element.repository.rootPath;
    item.iconPath = new vscode.ThemeIcon(element.repository.isInitialLoading ? "loading~spin" : "repo");
    item.contextValue = "soda.repository";
    return item;
  }

  getChildren(): RepositoryTreeElement[] {
    return this.repositories.map((repository) => ({ kind: "repository", repository }));
  }
}

interface SubmitTarget {
  repository: SodaRepository;
  cl: string;
}

class SodaSubmitViewProvider implements vscode.WebviewViewProvider, vscode.Disposable {
  private view: vscode.WebviewView | undefined;
  private target: SubmitTarget | undefined;
  private submitting = false;
  private readonly viewDisposables: vscode.Disposable[] = [];

  constructor(private readonly context: vscode.ExtensionContext) {}

  resolveWebviewView(view: vscode.WebviewView): void {
    this.clearViewDisposables();
    this.view = view;
    view.webview.options = { enableScripts: true };
    this.viewDisposables.push(
      view.webview.onDidReceiveMessage(async (message: unknown) => {
        if (!isRecord(message) || typeof message.type !== "string") {
          return;
        }

        if (message.type === "saveDraft" && typeof message.description === "string") {
          await this.saveDraft(message.description);
          return;
        }

        if (message.type === "submit" && typeof message.description === "string") {
          await this.submit(message.description);
        }
      }),
      view.onDidDispose(() => {
        this.clearViewDisposables();
        if (this.view === view) {
          this.view = undefined;
        }
      }),
    );
    this.render();
  }

  async show(repository: SodaRepository, cl: string): Promise<void> {
    this.target = { repository, cl };
    await vscode.commands.executeCommand("soda.submit.focus");
    this.view?.show(false);
    this.render();
  }

  /** Update displayed file count without resetting an in-progress draft in the textarea. */
  syncTarget(repositories: readonly SodaRepository[]): void {
    if (!this.target) {
      return;
    }
    if (!repositories.includes(this.target.repository)) {
      this.target = undefined;
      this.render();
      return;
    }
    if (!this.view) {
      return;
    }
    void this.view.webview.postMessage({
      type: "meta",
      repository: this.target.repository.label,
      cl: this.target.cl,
      fileCount: this.target.repository.fileCountForChangelist(this.target.cl),
    });
  }

  dispose(): void {
    this.clearViewDisposables();
    this.view = undefined;
    this.target = undefined;
  }

  private clearViewDisposables(): void {
    while (this.viewDisposables.length > 0) {
      this.viewDisposables.pop()?.dispose();
    }
  }

  private async saveDraft(description: string): Promise<void> {
    if (!this.target) {
      return;
    }
    await this.context.workspaceState.update(this.draftKey(this.target), description);
  }

  private async submit(description: string): Promise<void> {
    const target = this.target;
    if (!target || this.submitting) {
      return;
    }

    const trimmed = description.trim();
    if (!trimmed) {
      this.render({ text: "Description is required.", kind: "error" });
      return;
    }

    this.submitting = true;
    void this.view?.webview.postMessage({ type: "busy", busy: true });
    try {
      await this.context.workspaceState.update(this.draftKey(target), trimmed);
      const submitted = await target.repository.submitWithDescription(target.cl, trimmed);
      if (submitted) {
        await this.context.workspaceState.update(this.draftKey(target), undefined);
        this.render({ text: "Submitted.", kind: "info" });
      }
    } finally {
      this.submitting = false;
      void this.view?.webview.postMessage({ type: "busy", busy: false });
    }
  }

  private render(status?: { text: string; kind: "info" | "error" }): void {
    const view = this.view;
    if (!view) {
      return;
    }

    const nonce = createNonce();
    const target = this.target;
    if (!target) {
      view.webview.html = submitViewHtml(view.webview, nonce, undefined, "", status);
      return;
    }

    const draft = this.context.workspaceState.get(this.draftKey(target), "");
    view.webview.html = submitViewHtml(view.webview, nonce, {
      repository: target.repository.label,
      cl: target.cl,
      fileCount: target.repository.fileCountForChangelist(target.cl),
    }, draft, status);
  }

  private draftKey(target: SubmitTarget): string {
    return `soda.submitDraft:${target.repository.rootPath}:${target.cl}`;
  }
}

class SodaRepository implements vscode.Disposable {
  readonly id: string;

  private readonly client: SdClient;
  private readonly rootUri: vscode.Uri;
  private readonly groups = new Map<string, vscode.SourceControlResourceGroup>();
  private readonly watchers: vscode.FileSystemWatcher[] = [];
  private readonly materializeCache = new MaterializeCache<MaterializedFileRecord>();
  private readonly scheduler: RefreshScheduler;
  private files: FileDiffRecord[] = [];
  private readonly pendingChangelists = new Set<string>();
  private issue: CapabilityIssue | undefined;
  private loading = false;
  private hasLoadedOnce = false;
  private capabilitiesVerified = false;
  private forceNextCapabilityCheck = false;
  private lastSnapshotKey: string | undefined;
  private streamOrBranch: string | undefined;
  private refreshGeneration = 0;
  private inactive = false;
  private sourceControl: vscode.SourceControl | undefined;
  private statusBar: vscode.StatusBarItem | undefined;
  private disposed = false;

  constructor(
    id: string,
    private readonly folder: vscode.WorkspaceFolder,
    private readonly output: vscode.OutputChannel,
    private readonly documents: SodaDocumentProvider,
    private readonly onDidRefresh: () => void,
  ) {
    this.id = id;
    this.rootUri = vscode.Uri.file(findRepositoryRoot(folder.uri.fsPath) ?? folder.uri.fsPath);
    this.client = new SdClient(this.rootUri.fsPath, output);
    this.scheduler = new RefreshScheduler(() => this.executeRefresh(), REFRESH_DEBOUNCE_MS);
  }

  get label(): string {
    return path.basename(this.rootUri.fsPath);
  }

  get rootPath(): string {
    return this.rootUri.fsPath;
  }

  get touchedFileCount(): number {
    return this.files.length;
  }

  get isInitialLoading(): boolean {
    return this.loading && !this.hasLoadedOnce;
  }

  get isInactive(): boolean {
    return this.inactive;
  }

  fileCountForChangelist(cl: string): number {
    return this.files.filter((file) => (file.cl ?? "default") === cl).length;
  }

  findRecordForUri(uri: vscode.Uri): FileDiffRecord | undefined {
    if (!this.contains(uri)) {
      return undefined;
    }
    const target = this.relativePath(uri);
    const normalizedTarget = IS_WINDOWS ? target.toLowerCase() : target;
    return this.files.find((file) => (IS_WINDOWS ? file.path.toLowerCase() : file.path) === normalizedTarget);
  }

  ownsResourceGroup(group: vscode.SourceControlResourceGroup): string | undefined {
    for (const [cl, candidate] of this.groups) {
      if (candidate === group) {
        return cl;
      }
    }
    return undefined;
  }

  resourceUri(filePath: string): vscode.Uri {
    return vscode.Uri.file(path.join(this.rootUri.fsPath, filePath));
  }

  /** Create SCM + status chrome and watchers without blocking on the first status snapshot. */
  attach(): void {
    if (this.sourceControl || this.disposed) {
      return;
    }
    this.output.appendLine(`Initializing soda SCM provider for ${this.folder.name} at ${this.folder.uri.fsPath}; repository root ${this.rootUri.fsPath}`);
    this.sourceControl = vscode.scm.createSourceControl(`soda.${this.id}`, "soda", this.rootUri);
    this.sourceControl.inputBox.placeholder = "Description for sd submit";
    this.sourceControl.acceptInputCommand = {
      command: "soda.submit",
      title: "Submit Changelist",
      arguments: [this],
    };
    this.statusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 100);
    this.statusBar.name = "soda";
    this.statusBar.command = "soda.showOutput";
    this.statusBar.text = "$(sync~spin) soda";
    this.statusBar.tooltip = `soda SCM loading: ${path.basename(this.rootUri.fsPath)}`;
    this.statusBar.show();
    this.documents.register(this);
    this.groupFor("default");
    this.startWatchers();
    this.loading = !this.hasLoadedOnce;
    this.output.appendLine(`Registered soda SCM provider for ${this.folder.name}.`);
    this.onDidRefresh();
  }

  /** Debounced refresh for file saves, watcher events, and focus regain. */
  scheduleRefresh(): void {
    if (this.disposed || this.inactive) {
      return;
    }
    this.scheduler.schedule(false);
  }

  /** Immediate single-flight refresh for explicit user actions and post-mutation updates. */
  async refresh(options?: { forceCapabilityCheck?: boolean; reactivate?: boolean }): Promise<void> {
    if (this.disposed) {
      return;
    }
    if (options?.forceCapabilityCheck) {
      this.capabilitiesVerified = false;
      this.forceNextCapabilityCheck = true;
      this.lastSnapshotKey = undefined;
    }
    if (options?.reactivate && this.inactive) {
      this.inactive = false;
      this.issue = undefined;
      this.lastSnapshotKey = undefined;
      this.attach();
    }
    if (!this.sourceControl || this.inactive) {
      return;
    }
    await this.scheduler.runNow();
  }

  private async executeRefresh(): Promise<void> {
    if (!this.sourceControl || this.disposed || this.inactive) {
      return;
    }

    const generation = ++this.refreshGeneration;
    const isFirstLoad = !this.hasLoadedOnce;
    this.loading = true;
    if (isFirstLoad) {
      if (this.statusBar) {
        this.statusBar.text = "$(sync~spin) soda";
        this.statusBar.tooltip = `soda SCM loading: ${path.basename(this.rootUri.fsPath)}`;
      }
      this.onDidRefresh();
    }

    try {
      const shouldCheckCapabilities = !this.capabilitiesVerified || this.forceNextCapabilityCheck || this.issue !== undefined;
      this.forceNextCapabilityCheck = false;
      if (shouldCheckCapabilities) {
        const issue = await this.checkCapabilities();
        if (this.disposed || generation !== this.refreshGeneration) {
          return;
        }
        if (issue) {
          this.loading = false;
          this.hasLoadedOnce = true;
          this.lastSnapshotKey = undefined;
          if (this.stopIfIneligible(issue.message)) {
            this.reportIssue(issue);
            return;
          }
          this.reportIssue(issue);
          return;
        }
        this.capabilitiesVerified = true;
      }

      this.issue = undefined;
      // List from status only. Full-tree sd diff is multi-minute on large opened sets
      // (kb measured ~197s / 3MB for 176 files) and is never needed for the tree.
      const data = await this.client.data(["status"]);
      if (this.disposed || generation !== this.refreshGeneration) {
        return;
      }
      if (!isStatusSnapshot(data)) {
        this.loading = false;
        this.hasLoadedOnce = true;
        this.lastSnapshotKey = undefined;
        this.reportIssue({
          reason: "malformed",
          message: "sd status did not return a files array in its JSON envelope.",
          recovery: "Update sd or fix the sd status contract before enabling the SCM provider.",
        });
        this.clearGroups();
        return;
      }

      if (data.summary?.initialized === false) {
        this.loading = false;
        this.hasLoadedOnce = true;
        this.lastSnapshotKey = undefined;
        this.markIneligible("Not a soda workspace.");
        return;
      }

      const pendingKey = [...this.pendingChangelists].sort().join(",");
      const snapshotToken = data.summary?.snapshotToken;
      const snapshotKey = snapshotToken ? `${snapshotToken}|${pendingKey}` : undefined;
      if (snapshotKey && snapshotKey === this.lastSnapshotKey && this.hasLoadedOnce) {
        this.loading = false;
        return;
      }

      const files = data.files.map(fileDiffFromStatus);
      this.files = files;
      this.streamOrBranch = data.summary?.stream ?? data.summary?.branch ?? undefined;
      this.lastSnapshotKey = snapshotKey;
      this.loading = false;
      this.hasLoadedOnce = true;
      this.materializeCache.invalidateAll();
      this.documents.invalidateRepository(this.id);
      this.updateResourceGroups(files);
      this.output.appendLine(`soda refresh for ${this.folder.name}: ${files.length} file(s) via status.`);
      this.onDidRefresh();
    } catch (error) {
      if (this.disposed || generation !== this.refreshGeneration) {
        return;
      }
      this.loading = false;
      this.hasLoadedOnce = true;
      this.lastSnapshotKey = undefined;
      const message = errorToMessage(error);
      this.output.appendLine(message);
      if (this.stopIfIneligible(message)) {
        this.reportIssue({
          reason: "setup",
          message,
          recovery: "Open a soda git workspace to use the soda SCM provider.",
        });
        return;
      }
      this.onDidRefresh();
      void vscode.window.showErrorMessage(`soda refresh failed: ${message}`);
    }
  }

  async openDiff(record: FileDiffRecord): Promise<void> {
    const cl = record.cl ?? "default";
    const materialized = await this.readMaterialized(record.path, cl);
    if (materialized.binary) {
      const document = await vscode.workspace.openTextDocument(this.documents.binarySummaryUri(this, record.path, cl));
      await vscode.window.showTextDocument(document, { preview: false });
      return;
    }

    const left = materialized.base === null
      ? this.documents.emptyUri(this, record.path)
      : this.documents.materializedUri(this, record.path, cl, "base");
    const right = materialized.post === null
      ? this.documents.emptyUri(this, record.path)
      : this.documents.materializedUri(this, record.path, cl, "post");
    await vscode.commands.executeCommand("vscode.diff", left, right, `soda: ${record.path} (${cl})`);
  }

  relativePath(uri: vscode.Uri): string {
    return path.relative(this.rootUri.fsPath, uri.fsPath).split(path.sep).join("/");
  }

  contains(uri: vscode.Uri): boolean {
    if (uri.scheme !== "file") {
      return false;
    }
    return isPathInsideRoot(this.rootUri.fsPath, uri.fsPath, IS_WINDOWS);
  }

  async createChangelist(): Promise<void> {
    const cl = await promptChangelist("Create changelist");
    if (!cl) {
      return;
    }

    this.pendingChangelists.add(cl);
    this.lastSnapshotKey = undefined;
    this.output.appendLine(`Created pending soda changelist ${cl}.`);
    this.onDidRefresh();
  }

  async moveFileToChangelist(record: FileDiffRecord, target?: string): Promise<void> {
    const cl = target ?? await this.pickTargetChangelist("Move file to changelist", record.cl ?? "default");
    if (!cl) {
      return;
    }
    await this.moveFile(record, cl);
  }

  async moveFileToDefault(record: FileDiffRecord): Promise<void> {
    await this.moveFile(record, "default");
  }

  private async moveFile(record: FileDiffRecord, target: string): Promise<void> {
    if ((record.cl ?? "default") === target) {
      void vscode.window.showInformationMessage(`${record.path} is already in ${target}.`);
      return;
    }

    try {
      await this.client.data(["assign", "-c", target, record.path]);
      this.pendingChangelists.delete(target);
      this.lastSnapshotKey = undefined;
      await this.refresh();
    } catch (error) {
      void vscode.window.showErrorMessage(`soda assign failed: ${errorToMessage(error)}`);
    }
  }

  async pickTargetChangelist(title: string, current = "default"): Promise<string | undefined> {
    const names = this.changelistNames().filter((name) => name !== current);
    const createLabel = "$(add) Create new changelist";
    const picked = await vscode.window.showQuickPick(
      [
        ...names.map((name) => ({ label: name, description: name === "default" ? "default changelist" : undefined })),
        { label: createLabel },
      ],
      { title, placeHolder: "Choose a target changelist." },
    );
    if (!picked) {
      return undefined;
    }
    if (picked.label !== createLabel) {
      return picked.label;
    }

    const created = await promptChangelist("Create changelist");
    if (created) {
      this.pendingChangelists.add(created);
      this.lastSnapshotKey = undefined;
      this.onDidRefresh();
    }
    return created;
  }

  private changelistNames(): string[] {
    const names = new Set<string>(["default", ...this.pendingChangelists]);
    for (const file of this.files) {
      names.add(file.cl ?? "default");
    }
    return [...names].sort((left, right) => left.localeCompare(right));
  }

  async moveCurrentChunk(editor: vscode.TextEditor, target: string | undefined): Promise<void> {
    if (editor.document.isDirty) {
      const choice = await vscode.window.showWarningMessage(
        "Save the file before moving a chunk so soda can match the on-disk change.",
        "Save & Move",
      );
      if (choice !== "Save & Move") {
        return;
      }
      const saved = await editor.document.save();
      if (!saved) {
        return;
      }
    }

    const filePath = this.relativePath(editor.document.uri);
    const line = editor.selection.active.line + 1;
    let chunk: ChunkRecord | undefined;
    try {
      chunk = await this.findChunkAt(filePath, line);
    } catch (error) {
      void vscode.window.showErrorMessage(`soda chunks failed: ${errorToMessage(error)}`);
      return;
    }
    if (!chunk) {
      void vscode.window.showErrorMessage(`No soda change chunk at ${filePath}:${line}.`);
      return;
    }

    const spec = chunkSpec(filePath, chunk);
    const args = target ? ["chunk", "-c", target, spec] : ["chunk", "-d", spec];
    try {
      await this.client.data(args);
      if (target) {
        this.pendingChangelists.delete(target);
      }
      this.lastSnapshotKey = undefined;
      await this.refresh();
    } catch (error) {
      void vscode.window.showErrorMessage(`soda chunk failed: ${errorToMessage(error)}`);
    }
  }

  async openFile(record: FileDiffRecord): Promise<void> {
    if (record.action === "delete") {
      void vscode.window.showInformationMessage(`${record.path} is deleted in the working tree. Use Open Diff to view its base content.`);
      return;
    }
    const document = await vscode.workspace.openTextDocument(this.resourceUri(record.path));
    await vscode.window.showTextDocument(document, { preview: false });
  }

  openVdiff(cl?: string): void {
    this.client.spawnDetached(cl ? ["vdiff", "-c", cl] : ["vdiff"]);
  }

  async revertFile(record: FileDiffRecord): Promise<void> {
    const cl = record.cl ?? "default";
    const prompt = record.action === "add"
      ? `Revert and delete untracked file ${record.path}?`
      : `Revert changes to ${record.path} in soda changelist ${cl}?`;
    const confirmed = await vscode.window.showWarningMessage(
      prompt,
      { modal: true },
      "Revert",
    );
    if (confirmed !== "Revert") {
      return;
    }
    try {
      await this.client.data(["revert", "-c", cl, record.path]);
      this.lastSnapshotKey = undefined;
      await this.refresh();
    } catch (error) {
      void vscode.window.showErrorMessage(`soda revert failed: ${errorToMessage(error)}`);
    }
  }

  async deleteChangelist(cl: string): Promise<void> {
    if (cl === "default") {
      void vscode.window.showErrorMessage("Cannot delete the default changelist.");
      return;
    }
    const fileCount = this.fileCountForChangelist(cl);
    if (fileCount > 0) {
      void vscode.window.showErrorMessage(`Changelist ${cl} still has ${fileCount} file(s). Move or revert them first.`);
      return;
    }
    const wasLocalPending = this.pendingChangelists.delete(cl);
    try {
      await this.client.data(["change", "delete", cl]);
    } catch (error) {
      const message = errorToMessage(error);
      if (!wasLocalPending || !/not found|does not exist|no such changelist/i.test(message)) {
        void vscode.window.showErrorMessage(`soda change delete failed: ${message}`);
        return;
      }
    }
    this.lastSnapshotKey = undefined;
    await this.refresh();
  }

  async revertChangelist(cl: string): Promise<void> {
    const confirmed = await vscode.window.showWarningMessage(
      `Revert all files in soda changelist ${cl}?`,
      { modal: true },
      "Revert",
    );
    if (confirmed !== "Revert") {
      return;
    }
    try {
      await this.client.data(["revert", "-c", cl, "-a"]);
      this.lastSnapshotKey = undefined;
      await this.refresh();
    } catch (error) {
      void vscode.window.showErrorMessage(`soda revert failed: ${errorToMessage(error)}`);
    }
  }

  async readMaterialized(filePath: string, cl: string): Promise<MaterializedFileRecord> {
    return this.materializeCache.getOrLoad(cl, filePath, async () => {
      const data = await this.client.data(["materialize", filePath, "-c", cl]);
      if (!Array.isArray(data)) {
        throw new Error("sd materialize returned malformed output.");
      }
      const record = data.find(isMaterializedFileRecord);
      if (!record) {
        throw new Error(`sd materialize did not return content for ${filePath} in ${cl}.`);
      }
      return record;
    });
  }

  async submitFromInputBox(): Promise<boolean> {
    const description = this.sourceControl?.inputBox.value.trim() ?? "";
    if (!description) {
      return false;
    }
    await this.submitWithDescription("default", description);
    return true;
  }

  async submitWithDescription(cl: string, description: string): Promise<boolean> {
    const hasFiles = this.files.some((file) => (file.cl ?? "default") === cl);
    if (!hasFiles) {
      void vscode.window.showErrorMessage(`Cannot submit empty soda changelist ${cl}. Move a file or chunk into it first.`);
      return false;
    }

    const trimmed = description.trim();
    if (!trimmed) {
      void vscode.window.showErrorMessage("soda submit needs a description.");
      return false;
    }

    const args = ["submit", "-c", cl, "-d", trimmed];
    try {
      await this.client.data(args, SD_SUBMIT_TIMEOUT_MS);
      if (this.sourceControl) {
        this.sourceControl.inputBox.value = "";
      }
      this.pendingChangelists.delete(cl);
      this.lastSnapshotKey = undefined;
      await this.refresh();
      return true;
    } catch (error) {
      void vscode.window.showErrorMessage(`soda submit failed: ${errorToMessage(error)}`);
      return false;
    }
  }

  dispose(): void {
    this.disposed = true;
    this.scheduler.dispose();
    this.client.dispose();
    this.materializeCache.invalidateAll();
    this.disposeWatchers();
    this.disposeChrome();
  }

  private startWatchers(): void {
    if (this.watchers.length > 0 || this.disposed) {
      return;
    }
    const patterns = [".sd/**", ".git/HEAD", ".git/index"];
    for (const pattern of patterns) {
      const watcher = vscode.workspace.createFileSystemWatcher(new vscode.RelativePattern(this.rootUri, pattern));
      const trigger = () => this.scheduleRefresh();
      watcher.onDidChange(trigger);
      watcher.onDidCreate(trigger);
      watcher.onDidDelete(trigger);
      this.watchers.push(watcher);
    }
  }

  private disposeWatchers(): void {
    while (this.watchers.length > 0) {
      this.watchers.pop()?.dispose();
    }
  }

  private disposeChrome(): void {
    this.documents.unregister(this);
    for (const group of this.groups.values()) {
      group.dispose();
    }
    this.groups.clear();
    this.statusBar?.dispose();
    this.statusBar = undefined;
    this.sourceControl?.dispose();
    this.sourceControl = undefined;
  }

  private async checkCapabilities(): Promise<CapabilityIssue | undefined> {
    let schema: SchemaSummary;
    try {
      schema = await this.client.schemaSummary();
    } catch (error) {
      if (isExecutableNotFound(error)) {
        const executable = getSdPath();
        return {
          reason: "setup",
          message: `VS Code could not start ${executable}.`,
          recovery: "If sd works in your terminal, set soda.sdPath to the full sd executable path in VS Code settings, then run soda: Refresh. VS Code's extension host may not inherit your terminal PATH.",
        };
      }
      const message = errorToMessage(error);
      if (isSodaIneligibleWorkspaceError(message)) {
        return {
          reason: "setup",
          message,
          recovery: "Open a soda git workspace to use the soda SCM provider.",
        };
      }
      return {
        reason: "malformed",
        message: `Cannot read sd capability schema: ${message}`,
        recovery: "Check the soda output channel for details, then run soda: Refresh.",
      };
    }

    if (compareVersions(schema.cliVersion, MINIMUM_SD_VERSION) < 0) {
      return {
        reason: "skewed",
        message: `Installed sd ${schema.cliVersion} is older than required ${MINIMUM_SD_VERSION}.`,
        recovery: "Update sd before enabling the soda SCM provider.",
      };
    }

    const commands = new Set(schema.commandPaths.map((parts) => parts.join(" ")));
    const missing = REQUIRED_COMMANDS.filter((command) => !commands.has(command));
    if (missing.length > 0) {
      return {
        reason: "missing",
        message: `Installed sd is missing required command(s): ${missing.join(", ")}.`,
        recovery: "Implement the missing capability in sd or descope the dependent extension feature.",
      };
    }

    return undefined;
  }

  private updateResourceGroups(files: FileDiffRecord[]): void {
    if (!this.sourceControl) {
      return;
    }
    const groups = groupChangelists(files);
    for (const { cl, files: records } of groups) {
      const group = this.groupFor(cl);
      group.resourceStates = records.map((record) => this.toResourceState(record));
    }

    for (const [cl, group] of [...this.groups]) {
      if (cl !== "default" && !groups.some((candidate) => candidate.cl === cl)) {
        group.dispose();
        this.groups.delete(cl);
      }
    }

    if (!groups.some((candidate) => candidate.cl === "default")) {
      this.groupFor("default").resourceStates = [];
    }
    this.sourceControl.count = files.length;
    if (this.statusBar) {
      const labelSuffix = this.streamOrBranch ? ` (${this.streamOrBranch})` : "";
      this.statusBar.text = `$(source-control) soda: ${files.length}`;
      this.statusBar.tooltip = `soda SCM${labelSuffix}: ${files.length} changed file(s) in ${this.rootUri.fsPath}`;
    }
  }

  changelistTreeElements(): Array<IssueTreeElement | LoadingTreeElement | ChangelistTreeElement> {
    if (this.issue) {
      return [{ kind: "issue", repository: this, issue: this.issue }];
    }

    if (this.inactive) {
      return [{
        kind: "issue",
        repository: this,
        issue: {
          reason: "setup",
          message: "Not a soda workspace.",
          recovery: "Run sd init in this repository, then run Soda: Refresh.",
        },
      }];
    }

    if (this.isInitialLoading) {
      return [{ kind: "loading", repository: this, message: "Loading soda changelists…" }];
    }

    return groupChangelists(this.files, this.pendingChangelists)
      .map(({ cl, files }) => ({
        kind: "changelist",
        repository: this,
        cl,
        files,
      }));
  }

  private toResourceState(record: FileDiffRecord): SodaResourceState {
    const resourceUri = this.resourceUri(record.path);
    const cl = record.cl ?? "default";
    const action = sodaActionDecoration(record.action);
    const moveOrigin = record.action === "move" && record.oldPath !== record.path
      ? ` from ${record.oldPath}`
      : "";
    const tooltip = record.format === "status"
      ? `${action.label}${moveOrigin} in ${cl}`
      : `${action.label}${moveOrigin} in ${cl}: +${record.additions} -${record.deletions}`;
    return {
      resourceUri,
      command: {
        command: "soda.openDiff",
        title: "Open Diff",
        arguments: [this, record],
      },
      decorations: {
        iconPath: new vscode.ThemeIcon(action.icon, new vscode.ThemeColor(action.color)),
        strikeThrough: action.strikeThrough,
        tooltip,
      },
      contextValue: `soda.file.${record.action}`,
      sodaRepository: this,
      sodaRecord: record,
    };
  }

  private async findChunkAt(filePath: string, line: number): Promise<ChunkRecord | undefined> {
    // Path-scoped sd chunks avoids generating full unified diff bodies.
    const data = await this.client.data(["chunks", filePath]);
    if (!Array.isArray(data)) {
      throw new Error("sd chunks returned malformed output.");
    }
    return findCoreChunkAt(data.filter(isChunkRecord), filePath, line, IS_WINDOWS);
  }

  private groupFor(cl: string): vscode.SourceControlResourceGroup {
    const existing = this.groups.get(cl);
    if (existing) {
      return existing;
    }
    const group = this.sourceControl!.createResourceGroup(`soda.${cl}`, cl === "default" ? "default" : `Change ${cl}`);
    group.hideWhenEmpty = false;
    this.groups.set(cl, group);
    return group;
  }

  private clearGroups(): void {
    for (const group of this.groups.values()) {
      group.resourceStates = [];
    }
    if (this.sourceControl) {
      this.sourceControl.count = 0;
    }
    if (this.statusBar) {
      this.statusBar.text = "$(source-control) soda";
      this.statusBar.tooltip = `soda SCM: ${path.basename(this.rootUri.fsPath)}`;
    }
  }

  private markIneligible(reason: string): void {
    this.inactive = true;
    this.files = [];
    this.materializeCache.invalidateAll();
    this.disposeWatchers();
    this.disposeChrome();
    this.output.appendLine(`Stopping soda for ${this.folder.name}: ${reason}`);
    this.onDidRefresh();
  }

  private stopIfIneligible(message: string): boolean {
    if (!isSodaIneligibleWorkspaceError(message)) {
      return false;
    }
    this.markIneligible("not a soda repository.");
    return true;
  }

  private reportIssue(issue: CapabilityIssue): void {
    const changed = !this.issue ||
      this.issue.reason !== issue.reason ||
      this.issue.message !== issue.message ||
      this.issue.recovery !== issue.recovery;
    this.issue = issue;
    this.files = [];
    this.clearGroups();
    if (this.statusBar) {
      this.statusBar.text = "$(warning) soda: setup";
      this.statusBar.tooltip = `${issue.message} ${issue.recovery}`;
    }
    this.onDidRefresh();

    const message = `soda ${issue.reason} issue for ${this.folder.name}: ${issue.message} ${issue.recovery}`;
    if (changed) {
      this.output.appendLine(message);
    }
  }
}

function extensionVersion(context: vscode.ExtensionContext): string {
  const packageJson: unknown = context.extension.packageJSON;
  if (typeof packageJson === "object" && packageJson !== null && "version" in packageJson) {
    const { version } = packageJson as { version?: unknown };
    if (typeof version === "string" && version.length > 0) {
      return version;
    }
  }
  return "unknown";
}

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  const output = vscode.window.createOutputChannel("soda");
  const documents = new SodaDocumentProvider();
  const repositories: SodaRepository[] = [];
  const treeRefresh = new vscode.EventEmitter<void>();
  const submitView = new SodaSubmitViewProvider(context);
  const folders = vscode.workspace.workspaceFolders ?? [];
  let nextRepoId = 0;

  output.appendLine(`soda extension ${extensionVersion(context)} activated. Workspace folders: ${folders.length}.`);

  context.subscriptions.push(
    output,
    documents,
    submitView,
    treeRefresh,
    vscode.workspace.registerTextDocumentContentProvider("soda-materialized", documents),
    vscode.workspace.registerTextDocumentContentProvider("soda-empty", documents),
    vscode.workspace.registerTextDocumentContentProvider("soda-binary-summary", documents),
    vscode.window.registerWebviewViewProvider("soda.submit", submitView),
    {
      dispose: () => {
        while (repositories.length > 0) {
          repositories.pop()?.dispose();
        }
      },
    },
  );

  const repoKey = (rootPath: string) => IS_WINDOWS ? rootPath.toLowerCase() : rootPath;

  const attachFolder = (folder: vscode.WorkspaceFolder): SodaRepository | undefined => {
    const repoRoot = findRepositoryRoot(folder.uri.fsPath);
    if (!repoRoot) {
      output.appendLine(`Skipping soda for ${folder.name} at ${folder.uri.fsPath}: not a git repository.`);
      return undefined;
    }
    const key = repoKey(repoRoot);
    if (repositories.some((existing) => repoKey(existing.rootPath) === key)) {
      return undefined;
    }
    const repository = new SodaRepository(`repo${nextRepoId++}`, folder, output, documents, () => treeRefresh.fire());
    repositories.push(repository);
    repository.attach();
    return repository;
  };

  // Attach SCM chrome and register tree providers before the first status
  // snapshot so VS Code never shows the missing-provider empty state while loading.
  for (const folder of folders) {
    attachFolder(folder);
  }
  const repositoriesView = vscode.window.createTreeView("soda.repositories", {
    treeDataProvider: new SodaRepositoriesTreeProvider(repositories, treeRefresh.event),
  });
  const changelistsView = vscode.window.createTreeView("soda.changelists", {
    treeDataProvider: new SodaTreeProvider(repositories, treeRefresh.event),
    showCollapseAll: true,
  });
  const updateViews = () => {
    const hasActiveRepo = repositories.some((repository) => !repository.isInactive);
    void vscode.commands.executeCommand("setContext", "soda.hasWorkspace", hasActiveRepo);
    const count = repositories.reduce((total, repository) => total + repository.touchedFileCount, 0);
    const badge = count > 0 ? { value: count, tooltip: `${count} soda touched file(s)` } : undefined;
    repositoriesView.badge = badge;
    changelistsView.badge = badge;
    submitView.syncTarget(repositories);
  };
  context.subscriptions.push(repositoriesView, changelistsView, treeRefresh.event(updateViews));
  updateViews();
  // Do not await the first status snapshot here. Returning from activate lets the
  // Loading tree row paint; refresh completes in the background.
  void Promise.all(repositories.map((repository) => repository.refresh()));

  const scheduleForUris = (uris: readonly vscode.Uri[]) => {
    const matched = new Set<SodaRepository>();
    for (const uri of uris) {
      for (const repository of repositories) {
        if (repository.contains(uri)) {
          matched.add(repository);
        }
      }
    }
    for (const repository of matched) {
      repository.scheduleRefresh();
    }
  };

  context.subscriptions.push(vscode.commands.registerCommand("soda.showOutput", () => {
    output.show();
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.refresh", async () => {
    await Promise.all(repositories.map((repository) => repository.refresh({
      forceCapabilityCheck: true,
      reactivate: true,
    })));
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.openDiff", async (target?: unknown, record?: FileDiffRecord) => {
    const resolved = await resolveResource(target, record, repositories);
    if (!resolved) {
      void vscode.window.showInformationMessage("No soda changes found for the selected file.");
      return;
    }
    await resolved.repository.openDiff(resolved.record);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.openFile", async (target?: unknown, record?: FileDiffRecord) => {
    const resolved = await resolveResource(target, record, repositories);
    if (!resolved) {
      void vscode.window.showErrorMessage("No soda file is selected.");
      return;
    }
    await resolved.repository.openFile(resolved.record);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.copyRelativePath", async (target?: unknown, record?: FileDiffRecord) => {
    const resolved = await resolveResource(target, record, repositories);
    if (!resolved) {
      void vscode.window.showErrorMessage("No soda file is selected.");
      return;
    }
    await vscode.env.clipboard.writeText(resolved.record.path);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.openVdiff", (target?: unknown) => {
    const changelist = resolveChangelist(target, repositories);
    if (changelist) {
      changelist.repository.openVdiff(changelist.cl);
      return;
    }
    const repository = resolveRepository(target, repositories);
    if (!repository) {
      void vscode.window.showErrorMessage("No soda workspace is active.");
      return;
    }
    repository.openVdiff();
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.submit", async (repository?: SodaRepository) => {
    const target = repository ?? repositories.find((candidate) => !candidate.isInactive) ?? repositories[0];
    if (!target) {
      void vscode.window.showErrorMessage("No soda workspace is active.");
      return;
    }
    if (await target.submitFromInputBox()) {
      return;
    }
    await submitView.show(target, "default");
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.createChangelist", async (repository?: unknown) => {
    const target = resolveRepository(repository, repositories);
    if (!target) {
      void vscode.window.showErrorMessage("No soda workspace is active.");
      return;
    }
    await target.createChangelist();
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.deleteChangelist", async (target?: unknown) => {
    const resolved = resolveChangelist(target, repositories);
    const repository = resolved?.repository ?? resolveRepository(target, repositories);
    const cl = resolved?.cl ?? await promptChangelist("Delete changelist");
    if (!repository || !cl) {
      return;
    }
    await repository.deleteChangelist(cl);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.submitChangelist", async (element?: unknown) => {
    const resolved = resolveChangelist(element, repositories);
    const target = resolved?.repository ?? resolveRepository(element, repositories);
    const cl = resolved?.cl ?? await promptChangelist("Submit changelist", "default");
    if (!target || !cl) {
      void vscode.window.showErrorMessage("No soda changelist is selected.");
      return;
    }
    await submitView.show(target, cl);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.moveFileToChangelist", async (target?: unknown, record?: FileDiffRecord) => {
    const resolved = await resolveResource(target, record, repositories);
    if (!resolved) {
      void vscode.window.showInformationMessage("No soda changes found for the selected file.");
      return;
    }
    await resolved.repository.moveFileToChangelist(resolved.record);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.moveFileToDefault", async (target?: unknown, record?: FileDiffRecord) => {
    const resolved = await resolveResource(target, record, repositories);
    if (!resolved) {
      void vscode.window.showInformationMessage("No soda changes found for the selected file.");
      return;
    }
    await resolved.repository.moveFileToDefault(resolved.record);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.moveCurrentChunkToChangelist", async () => {
    const editor = vscode.window.activeTextEditor;
    if (!editor) {
      void vscode.window.showErrorMessage("Open a file and place the cursor inside a changed chunk.");
      return;
    }
    const repository = repositories.find((candidate) => !candidate.isInactive && candidate.contains(editor.document.uri));
    if (!repository) {
      void vscode.window.showErrorMessage("The active file is not inside a soda workspace.");
      return;
    }
    const target = await repository.pickTargetChangelist("Move current chunk to changelist");
    if (!target) {
      return;
    }
    await repository.moveCurrentChunk(editor, target === "default" ? undefined : target);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.returnCurrentChunkToDefault", async () => {
    const editor = vscode.window.activeTextEditor;
    if (!editor) {
      void vscode.window.showErrorMessage("Open a file and place the cursor inside a changed chunk.");
      return;
    }
    const repository = repositories.find((candidate) => !candidate.isInactive && candidate.contains(editor.document.uri));
    if (!repository) {
      void vscode.window.showErrorMessage("The active file is not inside a soda workspace.");
      return;
    }
    await repository.moveCurrentChunk(editor, undefined);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.revertFile", async (target?: unknown, record?: FileDiffRecord) => {
    const resolved = await resolveResource(target, record, repositories);
    if (!resolved) {
      void vscode.window.showInformationMessage("No soda changes found for the selected file.");
      return;
    }
    await resolved.repository.revertFile(resolved.record);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.revertChangelist", async (target?: unknown, record?: FileDiffRecord) => {
    const resolvedChangelist = resolveChangelist(target, repositories);
    const resolvedFile = resolvedChangelist ? undefined : await resolveResource(target, record, repositories);
    const cl = resolvedChangelist?.cl ?? resolvedFile?.record.cl ?? await promptChangelist("Revert changelist", "default");
    if (!cl) {
      return;
    }
    const repository = resolvedChangelist?.repository ?? resolvedFile?.repository ?? resolveRepository(target, repositories);
    if (!repository) {
      void vscode.window.showErrorMessage("No soda workspace is active.");
      return;
    }
    await repository.revertChangelist(cl);
  }));
  context.subscriptions.push(
    vscode.workspace.onDidSaveTextDocument((document) => scheduleForUris([document.uri])),
    vscode.workspace.onDidCreateFiles((event) => scheduleForUris(event.files)),
    vscode.workspace.onDidDeleteFiles((event) => scheduleForUris(event.files)),
    vscode.workspace.onDidRenameFiles((event) => {
      const uris: vscode.Uri[] = [];
      for (const item of event.files) {
        uris.push(item.oldUri, item.newUri);
      }
      scheduleForUris(uris);
    }),
    vscode.window.onDidChangeWindowState((state) => {
      if (!state.focused) {
        return;
      }
      for (const repository of repositories) {
        repository.scheduleRefresh();
      }
    }),
    vscode.workspace.onDidChangeConfiguration((event) => {
      if (!event.affectsConfiguration("soda.sdPath")) {
        return;
      }
      void Promise.all(repositories.map((repository) => repository.refresh({
        forceCapabilityCheck: true,
        reactivate: true,
      })));
    }),
    vscode.workspace.onDidChangeWorkspaceFolders((event) => {
      const activeRoots = new Set<string>();
      for (const folder of vscode.workspace.workspaceFolders ?? []) {
        const root = findRepositoryRoot(folder.uri.fsPath);
        if (root) {
          activeRoots.add(repoKey(root));
        }
      }
      for (let index = repositories.length - 1; index >= 0; index -= 1) {
        if (!activeRoots.has(repoKey(repositories[index].rootPath))) {
          const [removed] = repositories.splice(index, 1);
          removed.dispose();
        }
      }
      const added: SodaRepository[] = [];
      for (const folder of event.added) {
        const repository = attachFolder(folder);
        if (repository) {
          added.push(repository);
        }
      }
      treeRefresh.fire();
      void Promise.all(added.map((repository) => repository.refresh()));
    }),
  );
}

export function deactivate(): void {
}

interface SdSpawnCommand {
  executable: string;
  args: string[];
  display: string;
}

function getSdPath(): string {
  const configured = vscode.workspace.getConfiguration("soda").get("sdPath", "sd");
  const trimmed = typeof configured === "string" ? configured.trim() : "";
  return trimmed.length > 0 ? trimmed : "sd";
}

function submitViewHtml(
  webview: vscode.Webview,
  nonce: string,
  target: { repository: string; cl: string; fileCount: number } | undefined,
  draft: string,
  status: { text: string; kind: "info" | "error" } | undefined,
): string {
  const body = target
    ? submitTargetHtml(target, draft, status)
    : `<p class="empty">Click the submit icon next to a changelist to draft its submit description.</p>`;

  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src ${webview.cspSource} 'unsafe-inline'; script-src 'nonce-${nonce}';">
  <meta name="viewport" content="width=device-width, initial-scale=1.0">
  <style>
    body {
      color: var(--vscode-foreground);
      font-family: var(--vscode-font-family);
      font-size: var(--vscode-font-size);
      margin: 0;
      padding: 12px;
    }
    .meta {
      color: var(--vscode-descriptionForeground);
      margin-bottom: 10px;
    }
    label {
      display: block;
      font-weight: 600;
      margin-bottom: 6px;
    }
    textarea {
      background: var(--vscode-input-background);
      border: 1px solid var(--vscode-input-border);
      color: var(--vscode-input-foreground);
      font-family: var(--vscode-editor-font-family);
      min-height: 140px;
      resize: vertical;
      width: 100%;
      box-sizing: border-box;
      padding: 8px;
    }
    button {
      background: var(--vscode-button-background);
      border: 0;
      color: var(--vscode-button-foreground);
      cursor: pointer;
      font-weight: 600;
      margin-top: 10px;
      padding: 9px 12px;
      width: 100%;
    }
    button:hover:not(:disabled) {
      background: var(--vscode-button-hoverBackground);
    }
    button:disabled {
      cursor: default;
      opacity: 0.6;
    }
    .message {
      color: var(--vscode-descriptionForeground);
      margin-top: 8px;
      min-height: 1.3em;
    }
    .message.error {
      color: var(--vscode-errorForeground);
    }
    .empty {
      color: var(--vscode-descriptionForeground);
    }
  </style>
</head>
<body>
  ${body}
  <script nonce="${nonce}">
    const vscode = acquireVsCodeApi();
    const meta = document.getElementById("meta");
    const textarea = document.getElementById("description");
    const submit = document.getElementById("submit");
    let timer;
    const triggerSubmit = () => {
      if (!submit || !textarea || submit.disabled) {
        return;
      }
      vscode.postMessage({ type: "submit", description: textarea.value });
    };
    if (textarea) {
      textarea.addEventListener("input", () => {
        clearTimeout(timer);
        timer = setTimeout(() => vscode.postMessage({ type: "saveDraft", description: textarea.value }), 200);
      });
      textarea.addEventListener("keydown", (event) => {
        if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
          event.preventDefault();
          triggerSubmit();
        }
      });
    }
    if (submit && textarea) {
      submit.addEventListener("click", triggerSubmit);
    }
    window.addEventListener("message", (event) => {
      const msg = event.data;
      if (!msg || typeof msg !== "object") {
        return;
      }
      if (msg.type === "meta" && meta) {
        meta.textContent = msg.repository + " / " + msg.cl + " / " + msg.fileCount + " file(s)";
      }
      if (msg.type === "busy" && submit) {
        submit.disabled = Boolean(msg.busy);
      }
    });
  </script>
</body>
</html>`;
}

function submitTargetHtml(
  target: { repository: string; cl: string; fileCount: number },
  draft: string,
  status: { text: string; kind: "info" | "error" } | undefined,
): string {
  const statusClass = status?.kind === "error" ? "message error" : "message";
  return `
    <div id="meta" class="meta">${escapeHtml(target.repository)} / ${escapeHtml(target.cl)} / ${target.fileCount} file(s)</div>
    <label for="description">Submit description</label>
    <textarea id="description" autofocus spellcheck="true">${escapeHtml(draft)}</textarea>
    <button id="submit">Submit ${escapeHtml(target.cl)}</button>
    <div class="${statusClass}">${escapeHtml(status?.text ?? "")}</div>`;
}

function createNonce(): string {
  return crypto.randomBytes(16).toString("hex");
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function findRepositoryRoot(startPath: string): string | undefined {
  let current = path.resolve(startPath);
  while (true) {
    if (fs.existsSync(path.join(current, ".git"))) {
      return current;
    }

    const parent = path.dirname(current);
    if (parent === current) {
      return undefined;
    }
    current = parent;
  }
}

function createSdSpawnCommand(executable: string, args: string[]): SdSpawnCommand {
  if (process.platform === "win32" && /\.(cmd|bat)$/i.test(executable)) {
    return {
      executable: "cmd.exe",
      args: ["/d", "/s", "/c", `call ${commandLine([executable, ...args])}`],
      display: `${executable} ${args.join(" ")}`,
    };
  }

  return {
    executable,
    args,
    display: `${executable} ${args.join(" ")}`,
  };
}

function commandLine(args: string[]): string {
  return args.map(quoteCmdArg).join(" ");
}

function quoteCmdArg(value: string): string {
  if (/["%\0\r\n]/.test(value)) {
    throw new Error("Cannot pass unsafe shell metacharacter to Windows batch wrapper.");
  }
  if (/^[A-Za-z0-9_.:\\/-]+$/.test(value)) {
    return value;
  }
  return `"${value}"`;
}

async function promptChangelist(title: string, value = ""): Promise<string | undefined> {
  const input = await vscode.window.showInputBox({
    title,
    value,
    prompt: "Enter a soda changelist name.",
    validateInput: (text) => text.trim().length === 0 ? "Changelist name is required." : undefined,
  });
  return input?.trim();
}

async function resolveResource(
  target: unknown,
  record: FileDiffRecord | undefined,
  repositories: readonly SodaRepository[],
): Promise<{ repository: SodaRepository; record: FileDiffRecord } | undefined> {
  if (target instanceof SodaRepository && record) {
    return { repository: target, record };
  }
  if (isSodaResourceState(target)) {
    return { repository: target.sodaRepository, record: target.sodaRecord };
  }
  if (isFileTreeElement(target)) {
    return { repository: target.repository, record: target.record };
  }
  const uri = target instanceof vscode.Uri ? target : vscode.window.activeTextEditor?.document.uri;
  if (!uri) {
    return undefined;
  }
  const repository = repositories.find((candidate) => !candidate.isInactive && candidate.contains(uri));
  if (!repository) {
    return undefined;
  }
  const existing = repository.findRecordForUri(uri);
  if (existing) {
    return { repository, record: existing };
  }
  await repository.refresh();
  const refreshed = repository.findRecordForUri(uri);
  return refreshed ? { repository, record: refreshed } : undefined;
}

function resolveChangelist(
  target: unknown,
  repositories: readonly SodaRepository[],
): { repository: SodaRepository; cl: string } | undefined {
  if (isChangelistTreeElement(target)) {
    return { repository: target.repository, cl: target.cl };
  }
  if (isSourceControlResourceGroup(target)) {
    for (const repository of repositories) {
      const cl = repository.ownsResourceGroup(target);
      if (cl !== undefined) {
        return { repository, cl };
      }
    }
  }
  return undefined;
}

function resolveRepository(value: unknown, repositories: readonly SodaRepository[]): SodaRepository | undefined {
  if (value instanceof SodaRepository) {
    return value;
  }
  if (isRepositoryTreeElement(value)) {
    return value.repository;
  }
  return repositories.find((candidate) => !candidate.isInactive) ?? repositories[0];
}

function isSourceControlResourceGroup(value: unknown): value is vscode.SourceControlResourceGroup {
  return isRecord(value) && typeof value.id === "string" && typeof value.label === "string" && Array.isArray(value.resourceStates);
}

function isRepositoryTreeElement(value: unknown): value is RepositoryTreeElement {
  if (!isRecord(value)) {
    return false;
  }
  return value.kind === "repository" &&
    value.repository instanceof SodaRepository;
}

function isChangelistTreeElement(value: unknown): value is ChangelistTreeElement {
  if (!isRecord(value)) {
    return false;
  }
  return value.kind === "changelist" &&
    value.repository instanceof SodaRepository &&
    typeof value.cl === "string" &&
    Array.isArray(value.files) &&
    value.files.every(isFileDiffRecord);
}

function isFileTreeElement(value: unknown): value is FileTreeElement {
  if (!isRecord(value)) {
    return false;
  }
  return value.kind === "file" &&
    value.repository instanceof SodaRepository &&
    isFileDiffRecord(value.record);
}

function isSodaResourceState(value: unknown): value is SodaResourceState {
  if (!isRecord(value)) {
    return false;
  }
  return value.sodaRepository instanceof SodaRepository &&
    isFileDiffRecord(value.sodaRecord);
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function compareVersions(left: string, right: string): number {
  const leftParts = left.split(".").map((part) => Number.parseInt(part, 10) || 0);
  const rightParts = right.split(".").map((part) => Number.parseInt(part, 10) || 0);
  const length = Math.max(leftParts.length, rightParts.length);
  for (let index = 0; index < length; index += 1) {
    const difference = (leftParts[index] ?? 0) - (rightParts[index] ?? 0);
    if (difference !== 0) {
      return difference;
    }
  }
  return 0;
}

function errorToMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function isExecutableNotFound(error: unknown): boolean {
  return isRecord(error) && error.code === "ENOENT";
}
