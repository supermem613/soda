import * as cp from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as vscode from "vscode";

const MINIMUM_SD_VERSION = "0.5.0";
const REQUIRED_COMMANDS = [
  "schema",
  "diff",
  "materialize",
  "chunk",
  "reopen",
  "revert",
  "submit",
];

interface SdSuccessEnvelope {
  ok: true;
  command: string;
  data: unknown;
}

interface SdErrorEnvelope {
  ok: false;
  command: string;
  error: string;
  hint?: string;
}

interface SchemaSummary {
  schemaVersion: number;
  cliVersion: string;
  commandPaths: string[][];
}

interface FileDiffRecord {
  kind: "file";
  path: string;
  action: "edit" | "add" | "delete" | string;
  cl?: string;
  oldPath: string;
  newPath: string;
  format: string;
  additions: number;
  deletions: number;
  diff: string;
}

interface ChunkDiffRecord {
  kind: "chunk";
  path: string;
  index: number;
  worktreeStart: number;
  worktreeLines: number;
  headStart: number;
  headLines: number;
  cl: string;
}

interface MaterializedFileRecord {
  path: string;
  cl: string;
  action: string;
  type: string;
  binary: boolean;
  schemaVersion: number;
  base: string | null;
  post: string | null;
  baseSize?: number | null;
  postSize?: number | null;
  baseSha?: string | null;
  postSha?: string | null;
}

interface CapabilityIssue {
  reason: "setup" | "missing" | "malformed" | "skewed";
  message: string;
  recovery: string;
}

interface SodaResourceState extends vscode.SourceControlResourceState {
  readonly sodaRepository: SodaRepository;
  readonly sodaRecord: FileDiffRecord;
}

type SodaTreeElement = RepositoryTreeElement | IssueTreeElement | ChangelistTreeElement | FileTreeElement;

interface RepositoryTreeElement {
  kind: "repository";
  repository: SodaRepository;
}

interface IssueTreeElement {
  kind: "issue";
  repository: SodaRepository;
  issue: CapabilityIssue;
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

class SdClient {
  constructor(
    private readonly cwd: string,
    private readonly output: vscode.OutputChannel,
  ) {}

  async schemaSummary(): Promise<SchemaSummary> {
    const raw = await this.runRaw(["schema", "--summary"]);
    const parsed: unknown = JSON.parse(raw);
    if (!isSchemaSummary(parsed)) {
      throw new Error("sd schema --summary returned malformed output.");
    }
    return parsed;
  }

  async data(args: string[]): Promise<unknown> {
    const raw = await this.runRaw(args);
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed) || typeof parsed.ok !== "boolean") {
      throw new Error(`sd ${args[0] ?? ""} returned a malformed JSON envelope.`);
    }
    if (!parsed.ok) {
      if (!isSdErrorEnvelope(parsed)) {
        throw new Error(`sd ${args[0] ?? ""} returned a malformed error envelope.`);
      }
      const error = parsed;
      throw new Error(error.hint ? `${error.error}\n${error.hint}` : error.error);
    }
    if (!isSdSuccessEnvelope(parsed)) {
      throw new Error(`sd ${args[0] ?? ""} returned a malformed success envelope.`);
    }
    return parsed.data;
  }

  spawn(args: string[]): cp.ChildProcess {
    const executable = getSdPath();
    const command = createSdSpawnCommand(executable, args);
    this.output.appendLine(`> ${command.display}`);
    return cp.spawn(command.executable, command.args, { cwd: this.cwd });
  }

  private runRaw(args: string[]): Promise<string> {
    return new Promise((resolve, reject) => {
      const child = this.spawn(args);
      const stdout: Buffer[] = [];
      const stderr: Buffer[] = [];

      child.stdout?.on("data", (chunk: Buffer) => stdout.push(chunk));
      child.stderr?.on("data", (chunk: Buffer) => stderr.push(chunk));
      child.on("error", (error) => reject(error));
      child.on("close", (code) => {
        const out = Buffer.concat(stdout).toString("utf8");
        const err = Buffer.concat(stderr).toString("utf8");
        if (err.trim()) {
          this.output.appendLine(err.trim());
        }
        if (code === 0) {
          resolve(out);
          return;
        }
        reject(new Error(err.trim() || out.trim() || `sd exited with code ${code ?? "unknown"}.`));
      });
    });
  }
}

class SodaDocumentProvider implements vscode.TextDocumentContentProvider {
  private readonly repositories = new Map<string, SodaRepository>();

  register(repository: SodaRepository): void {
    this.repositories.set(repository.id, repository);
  }

  unregister(repository: SodaRepository): void {
    this.repositories.delete(repository.id);
  }

  materializedUri(repository: SodaRepository, filePath: string, cl: string, side: "base" | "post"): vscode.Uri {
    return vscode.Uri.from({
      scheme: "soda-materialized",
      authority: repository.id,
      path: `/${encodeURIComponent(filePath)}`,
      query: new URLSearchParams({ cl, side }).toString(),
    });
  }

  emptyUri(repository: SodaRepository, filePath: string): vscode.Uri {
    return vscode.Uri.from({
      scheme: "soda-empty",
      authority: repository.id,
      path: `/${encodeURIComponent(filePath)}`,
    });
  }

  binarySummaryUri(repository: SodaRepository, filePath: string, cl: string): vscode.Uri {
    return vscode.Uri.from({
      scheme: "soda-binary-summary",
      authority: repository.id,
      path: `/${encodeURIComponent(filePath)}`,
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

    const filePath = decodeURIComponent(uri.path.replace(/^\//, ""));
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

    if (element.kind === "changelist") {
      const item = new vscode.TreeItem(`${element.cl} (${element.files.length})`, vscode.TreeItemCollapsibleState.Expanded);
      item.contextValue = "soda.changelist";
      item.iconPath = new vscode.ThemeIcon("source-control");
      return item;
    }

    const action = sodaActionDecoration(element.record.action);
    const item = new vscode.TreeItem(element.record.path, vscode.TreeItemCollapsibleState.None);
    item.description = `${action.label} +${element.record.additions} -${element.record.deletions}`;
    item.iconPath = new vscode.ThemeIcon(action.icon, new vscode.ThemeColor(action.color));
    item.command = {
      command: "soda.openDiff",
      title: "Open Diff",
      arguments: [element.repository, element.record],
    };
    item.contextValue = `soda.${element.record.action}`;
    return item;
  }

  getChildren(element?: SodaTreeElement): SodaTreeElement[] {
    if (!element) {
      if (this.repositories.length === 1) {
        return this.repositories[0].changelistTreeElements();
      }
      return this.repositories.map((repository) => ({ kind: "repository", repository }));
    }

    if (element.kind === "repository") {
      return element.repository.changelistTreeElements();
    }

    if (element.kind === "issue") {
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
    item.description = `${element.repository.touchedFileCount} file(s)`;
    item.tooltip = element.repository.rootPath;
    item.iconPath = new vscode.ThemeIcon("repo");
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

class SodaSubmitViewProvider implements vscode.WebviewViewProvider {
  private view: vscode.WebviewView | undefined;
  private target: SubmitTarget | undefined;

  constructor(private readonly context: vscode.ExtensionContext) {}

  resolveWebviewView(view: vscode.WebviewView): void {
    this.view = view;
    view.webview.options = { enableScripts: true };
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
    });
    this.render();
  }

  async show(repository: SodaRepository, cl: string): Promise<void> {
    this.target = { repository, cl };
    await vscode.commands.executeCommand("soda.submit.focus");
    this.view?.show(false);
    this.render();
  }

  private async saveDraft(description: string): Promise<void> {
    if (!this.target) {
      return;
    }
    await this.context.workspaceState.update(this.draftKey(this.target), description);
  }

  private async submit(description: string): Promise<void> {
    const target = this.target;
    if (!target) {
      return;
    }

    const trimmed = description.trim();
    if (!trimmed) {
      this.render("Description is required.");
      return;
    }

    await this.context.workspaceState.update(this.draftKey(target), trimmed);
    const submitted = await target.repository.submitWithDescription(target.cl, trimmed);
    if (submitted) {
      await this.context.workspaceState.update(this.draftKey(target), undefined);
      this.render("Submitted.");
    }
  }

  private render(message = ""): void {
    const view = this.view;
    if (!view) {
      return;
    }

    const nonce = createNonce();
    const target = this.target;
    if (!target) {
      view.webview.html = submitViewHtml(view.webview, nonce, undefined, "", message);
      return;
    }

    const draft = this.context.workspaceState.get(this.draftKey(target), "");
    view.webview.html = submitViewHtml(view.webview, nonce, {
      repository: target.repository.label,
      cl: target.cl,
      fileCount: target.repository.fileCountForChangelist(target.cl),
    }, draft, message);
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
  private files: FileDiffRecord[] = [];
  private readonly pendingChangelists = new Set<string>();
  private issue: CapabilityIssue | undefined;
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

  fileCountForChangelist(cl: string): number {
    return this.files.filter((file) => (file.cl ?? "default") === cl).length;
  }

  resourceUri(filePath: string): vscode.Uri {
    return vscode.Uri.file(path.join(this.rootUri.fsPath, filePath));
  }

  async initialize(): Promise<void> {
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
    this.statusBar.text = "$(source-control) soda";
    this.statusBar.tooltip = `soda SCM: ${path.basename(this.rootUri.fsPath)}`;
    this.statusBar.show();
    this.documents.register(this);
    this.groupFor("default");
    this.output.appendLine(`Registered soda SCM provider for ${this.folder.name}.`);
    await this.refresh();
  }

  async refresh(): Promise<void> {
    if (!this.sourceControl || this.disposed) {
      return;
    }

    try {
      const issue = await this.checkCapabilities();
      if (issue) {
        this.reportIssue(issue);
        return;
      }
      this.issue = undefined;
      const data = await this.client.data(["diff"]);
      if (!Array.isArray(data)) {
        this.reportIssue({
          reason: "malformed",
          message: "sd diff did not return an array in its JSON envelope.",
          recovery: "Update sd or fix the sd diff contract before enabling the SCM provider.",
        });
        this.clearGroups();
        return;
      }
      const files = data.filter(isFileDiffRecord);
      this.files = files;
      this.updateResourceGroups(files);
      this.output.appendLine(`soda refresh for ${this.folder.name}: ${files.length} file(s).`);
      this.onDidRefresh();
    } catch (error) {
      this.output.appendLine(errorToMessage(error));
      void vscode.window.showErrorMessage(`soda refresh failed: ${errorToMessage(error)}`);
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
    const relative = path.relative(this.rootUri.fsPath, uri.fsPath);
    return relative.length > 0 && !relative.startsWith("..") && !path.isAbsolute(relative);
  }

  async createChangelist(): Promise<void> {
    const cl = await promptChangelist("Create changelist");
    if (!cl) {
      return;
    }

    this.pendingChangelists.add(cl);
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
      await this.client.data(["reopen", "-c", target, record.path]);
      this.pendingChangelists.delete(target);
      await this.refresh();
    } catch (error) {
      void vscode.window.showErrorMessage(`soda reopen failed: ${errorToMessage(error)}`);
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
    const filePath = this.relativePath(editor.document.uri);
    const line = editor.selection.active.line + 1;
    const chunk = await this.findChunkAt(filePath, line);
    if (!chunk) {
      void vscode.window.showErrorMessage(`No soda change chunk at ${filePath}:${line}.`);
      return;
    }

    const end = chunk.worktreeStart + Math.max(chunk.worktreeLines, 1) - 1;
    const spec = `${filePath}:${chunk.worktreeStart}-${end}`;
    const args = target ? ["chunk", "-c", target, spec] : ["chunk", "-d", spec];
    try {
      await this.client.data(args);
      if (target) {
        this.pendingChangelists.delete(target);
      }
      await this.refresh();
    } catch (error) {
      void vscode.window.showErrorMessage(`soda chunk failed: ${errorToMessage(error)}`);
    }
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
      await this.refresh();
    } catch (error) {
      void vscode.window.showErrorMessage(`soda revert failed: ${errorToMessage(error)}`);
    }
  }

  async readMaterialized(filePath: string, cl: string): Promise<MaterializedFileRecord> {
    const data = await this.client.data(["materialize", filePath, "-c", cl]);
    if (!Array.isArray(data)) {
      throw new Error("sd materialize returned malformed output.");
    }
    const record = data.find(isMaterializedFileRecord);
    if (!record) {
      throw new Error(`sd materialize did not return content for ${filePath} in ${cl}.`);
    }
    return record;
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
      await this.client.data(args);
      if (this.sourceControl) {
        this.sourceControl.inputBox.value = "";
      }
      this.pendingChangelists.delete(cl);
      await this.refresh();
      return true;
    } catch (error) {
      void vscode.window.showErrorMessage(`soda submit failed: ${errorToMessage(error)}`);
      return false;
    }
  }

  dispose(): void {
    this.disposed = true;
    this.documents.unregister(this);
    for (const group of this.groups.values()) {
      group.dispose();
    }
    this.groups.clear();
    this.statusBar?.dispose();
    this.sourceControl?.dispose();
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
      return {
        reason: "malformed",
        message: `Cannot read sd capability schema: ${errorToMessage(error)}`,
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
    const grouped = new Map<string, FileDiffRecord[]>();
    for (const file of files) {
      const cl = file.cl ?? "default";
      const current = grouped.get(cl) ?? [];
      current.push(file);
      grouped.set(cl, current);
    }

    for (const [cl, records] of grouped) {
      const group = this.groupFor(cl);
      group.resourceStates = records
        .sort((left, right) => left.path.localeCompare(right.path))
        .map((record) => this.toResourceState(record));
    }

    for (const [cl, group] of [...this.groups]) {
      if (cl !== "default" && !grouped.has(cl)) {
        group.dispose();
        this.groups.delete(cl);
      }
    }

    if (!grouped.has("default")) {
      this.groupFor("default").resourceStates = [];
    }
    this.sourceControl!.count = files.length;
    if (this.statusBar) {
      this.statusBar.text = `$(source-control) soda: ${files.length}`;
      this.statusBar.tooltip = `soda SCM: ${files.length} changed file(s) in ${this.rootUri.fsPath}`;
    }
  }

  changelistTreeElements(): Array<IssueTreeElement | ChangelistTreeElement> {
    if (this.issue) {
      return [{ kind: "issue", repository: this, issue: this.issue }];
    }

    const grouped = new Map<string, FileDiffRecord[]>();
    for (const file of this.files) {
      const cl = file.cl ?? "default";
      const current = grouped.get(cl) ?? [];
      current.push(file);
      grouped.set(cl, current);
    }

    if (!grouped.has("default")) {
      grouped.set("default", []);
    }
    for (const cl of this.pendingChangelists) {
      if (!grouped.has(cl)) {
        grouped.set(cl, []);
      }
    }

    return [...grouped]
      .sort(([left], [right]) => left.localeCompare(right))
      .map(([cl, files]) => ({
        kind: "changelist",
        repository: this,
        cl,
        files: files.sort((left, right) => left.path.localeCompare(right.path)),
      }));
  }

  private toResourceState(record: FileDiffRecord): SodaResourceState {
    const resourceUri = this.resourceUri(record.path);
    const cl = record.cl ?? "default";
    const action = sodaActionDecoration(record.action);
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
        tooltip: `${action.label} in ${cl}: +${record.additions} -${record.deletions}`,
      },
      contextValue: `soda.${record.action}`,
      sodaRepository: this,
      sodaRecord: record,
    };
  }

  private async findChunkAt(filePath: string, line: number): Promise<ChunkDiffRecord | undefined> {
    const data = await this.client.data(["diff"]);
    if (!Array.isArray(data)) {
      throw new Error("sd diff returned malformed output.");
    }
    return data
      .filter(isChunkDiffRecord)
      .find((chunk) => {
        if (chunk.path !== filePath) {
          return false;
        }
        const start = chunk.worktreeStart;
        const end = chunk.worktreeStart + Math.max(chunk.worktreeLines, 1) - 1;
        return start <= line && line <= end;
      });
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

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  const output = vscode.window.createOutputChannel("soda");
  const documents = new SodaDocumentProvider();
  const repositories: SodaRepository[] = [];
  const treeRefresh = new vscode.EventEmitter<void>();
  const submitView = new SodaSubmitViewProvider(context);
  const folders = vscode.workspace.workspaceFolders ?? [];

  output.appendLine(`soda extension activated. Workspace folders: ${folders.length}.`);

  context.subscriptions.push(output);
  context.subscriptions.push(vscode.workspace.registerTextDocumentContentProvider("soda-materialized", documents));
  context.subscriptions.push(vscode.workspace.registerTextDocumentContentProvider("soda-empty", documents));
  context.subscriptions.push(vscode.workspace.registerTextDocumentContentProvider("soda-binary-summary", documents));
  context.subscriptions.push(vscode.window.registerWebviewViewProvider("soda.submit", submitView));
  context.subscriptions.push(treeRefresh);

  for (const [index, folder] of folders.entries()) {
    const repository = new SodaRepository(`repo${index}`, folder, output, documents, () => treeRefresh.fire());
    repositories.push(repository);
    context.subscriptions.push(repository);
    await repository.initialize();
  }
  const repositoriesView = vscode.window.createTreeView("soda.repositories", {
    treeDataProvider: new SodaRepositoriesTreeProvider(repositories, treeRefresh.event),
  });
  const changelistsView = vscode.window.createTreeView("soda.changelists", {
    treeDataProvider: new SodaTreeProvider(repositories, treeRefresh.event),
    showCollapseAll: true,
  });
  const updateViewBadges = () => {
    const count = repositories.reduce((total, repository) => total + repository.touchedFileCount, 0);
    const badge = count > 0 ? { value: count, tooltip: `${count} soda touched file(s)` } : undefined;
    repositoriesView.badge = badge;
    changelistsView.badge = badge;
  };
  context.subscriptions.push(repositoriesView, changelistsView, treeRefresh.event(updateViewBadges));
  updateViewBadges();

  context.subscriptions.push(vscode.commands.registerCommand("soda.showOutput", () => {
    output.show();
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.refresh", async () => {
    await Promise.all(repositories.map((repository) => repository.refresh()));
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.openDiff", async (repositoryOrState?: SodaRepository | SodaResourceState | FileTreeElement, record?: FileDiffRecord) => {
    const resolved = resolveResource(repositoryOrState, record);
    if (!resolved) {
      void vscode.window.showErrorMessage("No soda file is selected.");
      return;
    }
    await resolved.repository.openDiff(resolved.record);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.submit", async (repository?: SodaRepository) => {
    const target = repository ?? repositories[0];
    if (!target) {
      void vscode.window.showErrorMessage("No soda workspace is active.");
      return;
    }
    await submitView.show(target, "default");
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.createChangelist", async (repository?: SodaRepository | RepositoryTreeElement) => {
    const target = resolveRepository(repository, repositories);
    if (!target) {
      void vscode.window.showErrorMessage("No soda workspace is active.");
      return;
    }
    await target.createChangelist();
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.submitChangelist", async (element?: ChangelistTreeElement | SodaRepository) => {
    const target = isChangelistTreeElement(element) ? element.repository : element instanceof SodaRepository ? element : repositories[0];
    const cl = isChangelistTreeElement(element) ? element.cl : await promptChangelist("Submit changelist", "default");
    if (!target || !cl) {
      void vscode.window.showErrorMessage("No soda changelist is selected.");
      return;
    }
    await submitView.show(target, cl);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.moveFileToChangelist", async (repositoryOrState?: SodaRepository | SodaResourceState | FileTreeElement, record?: FileDiffRecord) => {
    const resolved = resolveResource(repositoryOrState, record);
    if (!resolved) {
      void vscode.window.showErrorMessage("No soda file is selected.");
      return;
    }
    await resolved.repository.moveFileToChangelist(resolved.record);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.moveFileToDefault", async (repositoryOrState?: SodaRepository | SodaResourceState | FileTreeElement, record?: FileDiffRecord) => {
    const resolved = resolveResource(repositoryOrState, record);
    if (!resolved) {
      void vscode.window.showErrorMessage("No soda file is selected.");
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
    const repository = repositories.find((candidate) => candidate.contains(editor.document.uri));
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
    const repository = repositories.find((candidate) => candidate.contains(editor.document.uri));
    if (!repository) {
      void vscode.window.showErrorMessage("The active file is not inside a soda workspace.");
      return;
    }
    await repository.moveCurrentChunk(editor, undefined);
  }));
  context.subscriptions.push(vscode.commands.registerCommand("soda.revertChangelist", async (repositoryOrState?: SodaRepository | SodaResourceState | ChangelistTreeElement, record?: FileDiffRecord) => {
    const resolved = isChangelistTreeElement(repositoryOrState)
      ? undefined
      : resolveResource(repositoryOrState, record);
    const cl = isChangelistTreeElement(repositoryOrState)
      ? repositoryOrState.cl
      : resolved?.record.cl ?? await promptChangelist("Revert changelist", "default");
    if (!cl) {
      return;
    }
    const target = isChangelistTreeElement(repositoryOrState)
      ? repositoryOrState.repository
      : resolved?.repository ?? repositories[0];
    if (!target) {
      void vscode.window.showErrorMessage("No soda workspace is active.");
      return;
    }
    await target.revertChangelist(cl);
  }));
  context.subscriptions.push(vscode.workspace.onDidSaveTextDocument(async (document) => {
    await Promise.all(repositories
      .filter((repository) => repository.contains(document.uri))
      .map((repository) => repository.refresh()));
  }));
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
  if (configured !== "sd") {
    return configured;
  }

  return getDefaultWindowsSdShim() ?? configured;
}

function getDefaultWindowsSdShim(): string | undefined {
  if (process.platform !== "win32") {
    return undefined;
  }

  const npmShim = path.join(os.homedir(), "AppData", "Roaming", "npm", "sd.cmd");
  return fs.existsSync(npmShim) ? npmShim : undefined;
}

function submitViewHtml(
  webview: vscode.Webview,
  nonce: string,
  target: { repository: string; cl: string; fileCount: number } | undefined,
  draft: string,
  message: string,
): string {
  const body = target
    ? submitTargetHtml(target, draft, message)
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
    button:hover {
      background: var(--vscode-button-hoverBackground);
    }
    .message {
      color: var(--vscode-errorForeground);
      margin-top: 8px;
      min-height: 1.3em;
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
    const textarea = document.getElementById("description");
    const submit = document.getElementById("submit");
    let timer;
    if (textarea) {
      textarea.addEventListener("input", () => {
        clearTimeout(timer);
        timer = setTimeout(() => vscode.postMessage({ type: "saveDraft", description: textarea.value }), 200);
      });
    }
    if (submit && textarea) {
      submit.addEventListener("click", () => {
        vscode.postMessage({ type: "submit", description: textarea.value });
      });
    }
  </script>
</body>
</html>`;
}

function submitTargetHtml(target: { repository: string; cl: string; fileCount: number }, draft: string, message: string): string {
  return `
    <div class="meta">${escapeHtml(target.repository)} / ${escapeHtml(target.cl)} / ${target.fileCount} file(s)</div>
    <label for="description">Submit description</label>
    <textarea id="description" autofocus spellcheck="true">${escapeHtml(draft)}</textarea>
    <button id="submit">Submit ${escapeHtml(target.cl)}</button>
    <div class="message">${escapeHtml(message)}</div>`;
}

function createNonce(): string {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
  let text = "";
  for (let index = 0; index < 32; index += 1) {
    text += alphabet[Math.floor(Math.random() * alphabet.length)];
  }
  return text;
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

function sodaActionDecoration(action: string): { label: string; icon: string; color: string; strikeThrough: boolean } {
  switch (action) {
    case "add":
      return {
        label: "add",
        icon: "diff-added",
        color: "gitDecoration.addedResourceForeground",
        strikeThrough: false,
      };
    case "delete":
      return {
        label: "remove",
        icon: "diff-removed",
        color: "gitDecoration.deletedResourceForeground",
        strikeThrough: true,
      };
    case "edit":
      return {
        label: "update",
        icon: "diff-modified",
        color: "gitDecoration.modifiedResourceForeground",
        strikeThrough: false,
      };
    default:
      return {
        label: action,
        icon: "diff-modified",
        color: "gitDecoration.modifiedResourceForeground",
        strikeThrough: false,
      };
  }
}

function createSdSpawnCommand(executable: string, args: string[]): SdSpawnCommand {
  if (process.platform === "win32" && executable.toLowerCase().endsWith(".cmd")) {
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
  if (/^[A-Za-z0-9_.:\\/-]+$/.test(value)) {
    return value;
  }
  return `"${value.replace(/"/g, "\\\"")}"`;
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

async function promptDescription(title: string): Promise<string | undefined> {
  const input = await vscode.window.showInputBox({
    title,
    prompt: "Enter the sd submit description.",
    validateInput: (text) => text.trim().length === 0 ? "Description is required." : undefined,
  });
  return input?.trim();
}

function formatBinarySummary(filePath: string, materialized: MaterializedFileRecord): string {
  return [
    `soda binary change: ${filePath}`,
    "",
    `Changelist: ${materialized.cl}`,
    `Action: ${materialized.action}`,
    `Type: ${materialized.type}`,
    "",
    "Base:",
    `  Size: ${formatBinaryValue(materialized.baseSize, "bytes")}`,
    `  SHA-1: ${formatBinaryValue(materialized.baseSha)}`,
    "",
    "Post:",
    `  Size: ${formatBinaryValue(materialized.postSize, "bytes")}`,
    `  SHA-1: ${formatBinaryValue(materialized.postSha)}`,
    "",
    "Binary file content is not rendered as text. Metadata comes from sd materialize.",
  ].join("\n");
}

function formatBinaryValue(value: number | string | null | undefined, suffix = ""): string {
  if (value === null || value === undefined) {
    return "not available";
  }
  return suffix ? `${value} ${suffix}` : String(value);
}

function resolveResource(repositoryOrState: SodaRepository | SodaResourceState | FileTreeElement | undefined, record: FileDiffRecord | undefined): { repository: SodaRepository; record: FileDiffRecord } | undefined {
  if (repositoryOrState instanceof SodaRepository && record) {
    return { repository: repositoryOrState, record };
  }
  if (isSodaResourceState(repositoryOrState)) {
    return { repository: repositoryOrState.sodaRepository, record: repositoryOrState.sodaRecord };
  }
  if (isFileTreeElement(repositoryOrState)) {
    return { repository: repositoryOrState.repository, record: repositoryOrState.record };
  }
  return undefined;
}

function resolveRepository(value: SodaRepository | RepositoryTreeElement | undefined, repositories: readonly SodaRepository[]): SodaRepository | undefined {
  if (value instanceof SodaRepository) {
    return value;
  }
  if (isRepositoryTreeElement(value)) {
    return value.repository;
  }
  return repositories[0];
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

function isSdSuccessEnvelope(value: unknown): value is SdSuccessEnvelope {
  if (!isRecord(value)) {
    return false;
  }
  return value.ok === true &&
    typeof value.command === "string" &&
    Object.prototype.hasOwnProperty.call(value, "data");
}

function isSdErrorEnvelope(value: unknown): value is SdErrorEnvelope {
  if (!isRecord(value)) {
    return false;
  }
  return value.ok === false &&
    typeof value.command === "string" &&
    typeof value.error === "string" &&
    (value.hint === undefined || typeof value.hint === "string");
}

function isSchemaSummary(value: unknown): value is SchemaSummary {
  if (!isRecord(value)) {
    return false;
  }
  return value.schemaVersion === 1 &&
    typeof value.cliVersion === "string" &&
    Array.isArray(value.commandPaths) &&
    value.commandPaths.every((pathParts) => Array.isArray(pathParts) && pathParts.every((part) => typeof part === "string"));
}

function isFileDiffRecord(value: unknown): value is FileDiffRecord {
  if (!isRecord(value)) {
    return false;
  }
  return value.kind === "file" &&
    typeof value.path === "string" &&
    typeof value.action === "string" &&
    typeof value.oldPath === "string" &&
    typeof value.newPath === "string" &&
    typeof value.format === "string" &&
    typeof value.additions === "number" &&
    typeof value.deletions === "number" &&
    typeof value.diff === "string" &&
    (value.cl === undefined || typeof value.cl === "string");
}

function isChunkDiffRecord(value: unknown): value is ChunkDiffRecord {
  if (!isRecord(value)) {
    return false;
  }
  return value.kind === "chunk" &&
    typeof value.path === "string" &&
    typeof value.index === "number" &&
    typeof value.worktreeStart === "number" &&
    typeof value.worktreeLines === "number" &&
    typeof value.headStart === "number" &&
    typeof value.headLines === "number" &&
    typeof value.cl === "string";
}

function isMaterializedFileRecord(value: unknown): value is MaterializedFileRecord {
  if (!isRecord(value)) {
    return false;
  }
  return typeof value.path === "string" &&
    typeof value.cl === "string" &&
    typeof value.action === "string" &&
    typeof value.type === "string" &&
    typeof value.binary === "boolean" &&
    (value.schemaVersion === 1 || value.schemaVersion === 2) &&
    (value.base === null || typeof value.base === "string") &&
    (value.post === null || typeof value.post === "string") &&
    (value.baseSize === undefined || value.baseSize === null || typeof value.baseSize === "number") &&
    (value.postSize === undefined || value.postSize === null || typeof value.postSize === "number") &&
    (value.baseSha === undefined || value.baseSha === null || typeof value.baseSha === "string") &&
    (value.postSha === undefined || value.postSha === null || typeof value.postSha === "string");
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
