// Extension-owned Soda JSON contract helpers.
const SCHEMA_VERSION = 2;

type JsonValue = string | number | boolean | null | JsonValue[] | JsonObject;
type JsonObject = { [key: string]: JsonValue | undefined };
function isRuntimeString<TUnparsed>(value: TUnparsed): value is TUnparsed & string {
  return typeof value === "string";
}
function isRuntimeNumber<TUnparsed>(value: TUnparsed): value is TUnparsed & number {
  return typeof value === "number";
}
function isRuntimeBoolean<TUnparsed>(value: TUnparsed): value is TUnparsed & boolean {
  return typeof value === "boolean";
}
function isObjectOrNull<TUnparsed>(value: TUnparsed): value is TUnparsed & (object | null) {
  return typeof value === "object";
}

export const VSCODE_CORE_SCHEMA_VERSION = SCHEMA_VERSION;

export interface SdSuccessEnvelope {
  ok: true;
  command: string;
  schemaVersion: number;
  timingMs: number;
  data: unknown;
}

export interface SdErrorEnvelope {
  ok: false;
  command: string;
  schemaVersion: number;
  timingMs: number;
  error: string;
  hint?: string;
}

export interface SchemaSummary {
  schemaVersion: number;
  cliVersion: string;
  commandPaths: string[][];
}

export interface FileDiffRecord {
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

/** One opened path from `sd status` data.files — list-only, no patch body. */
export interface StatusOpenedFile {
  path: string;
  action: string;
  cl?: string;
  oldPath?: string;
  type?: string;
  auto?: boolean;
  keepLocal?: boolean;
}

export interface StatusSummary {
  initialized?: boolean;
  snapshotToken?: string;
  sodaStateToken?: string;
  branch?: string | null;
  stream?: string | null;
}

export interface StatusSnapshot {
  summary?: StatusSummary;
  files: StatusOpenedFile[];
}

export interface ChunkRecord {
  kind?: "chunk";
  path: string;
  index: number;
  worktreeStart: number;
  worktreeLines: number;
  headStart: number;
  headLines: number;
  cl: string;
}

export interface ChunkDiffRecord extends ChunkRecord {
  kind: "chunk";
}

export interface MaterializedFileRecord {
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

export interface ChangelistGroup {
  cl: string;
  files: FileDiffRecord[];
}

export interface ActionDecoration {
  label: string;
  icon: string;
  color: string;
  strikeThrough: boolean;
}

export function isSchemaSummary<TUnparsed>(value: TUnparsed): value is TUnparsed & SchemaSummary {
  if (!isRecord(value)) {
    return false;
  }
  return value.schemaVersion === SCHEMA_VERSION &&
    isRuntimeString(value.cliVersion) &&
    Array.isArray(value.commandPaths) &&
    value.commandPaths.every((pathParts) => Array.isArray(pathParts) && pathParts.every((part) => isRuntimeString(part)));
}

export function parseSdEnvelope(raw: string): SdSuccessEnvelope | SdErrorEnvelope {
  const parsed: unknown = JSON.parse(raw);
  if (isSdSuccessEnvelope(parsed) || isSdErrorEnvelope(parsed)) {
    return parsed;
  }
  throw new Error("sd returned a malformed JSON envelope.");
}

export function isFileDiffRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & FileDiffRecord {
  if (!isRecord(value)) {
    return false;
  }
  return value.kind === "file" &&
    isRuntimeString(value.path) &&
    isRuntimeString(value.action) &&
    isRuntimeString(value.oldPath) &&
    isRuntimeString(value.newPath) &&
    isRuntimeString(value.format) &&
    isRuntimeNumber(value.additions) &&
    isRuntimeNumber(value.deletions) &&
    isRuntimeString(value.diff) &&
    (value.cl === undefined || isRuntimeString(value.cl));
}

export function isStatusOpenedFile<TUnparsed>(value: TUnparsed): value is TUnparsed & StatusOpenedFile {
  if (!isRecord(value)) {
    return false;
  }
  return isRuntimeString(value.path) &&
    isRuntimeString(value.action) &&
    (value.cl === undefined || isRuntimeString(value.cl)) &&
    (value.oldPath === undefined || isRuntimeString(value.oldPath)) &&
    (value.type === undefined || isRuntimeString(value.type)) &&
    (value.auto === undefined || isRuntimeBoolean(value.auto)) &&
    (value.keepLocal === undefined || isRuntimeBoolean(value.keepLocal));
}

export function isStatusSummary<TUnparsed>(value: TUnparsed): value is TUnparsed & StatusSummary {
  if (!isRecord(value)) {
    return false;
  }
  return (value.initialized === undefined || isRuntimeBoolean(value.initialized)) &&
    (value.snapshotToken === undefined || isRuntimeString(value.snapshotToken)) &&
    (value.sodaStateToken === undefined || isRuntimeString(value.sodaStateToken)) &&
    (value.branch === undefined || value.branch === null || isRuntimeString(value.branch)) &&
    (value.stream === undefined || value.stream === null || isRuntimeString(value.stream));
}

export function isStatusSnapshot<TUnparsed>(value: TUnparsed): value is TUnparsed & StatusSnapshot {
  if (!isRecord(value)) {
    return false;
  }
  return Array.isArray(value.files) &&
    value.files.every(isStatusOpenedFile) &&
    (value.summary === undefined || isStatusSummary(value.summary));
}

/** Map a status opened file into the list shape the SCM tree already consumes. */
export function fileDiffFromStatus(file: StatusOpenedFile): FileDiffRecord {
  return {
    kind: "file",
    path: file.path,
    action: file.action,
    cl: file.cl,
    oldPath: file.oldPath ?? file.path,
    newPath: file.path,
    format: "status",
    additions: 0,
    deletions: 0,
    diff: "",
  };
}

export function isChunkRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & ChunkRecord {
  if (!isRecord(value)) {
    return false;
  }
  return (value.kind === undefined || value.kind === "chunk") &&
    isRuntimeString(value.path) &&
    isRuntimeNumber(value.index) &&
    isRuntimeNumber(value.worktreeStart) &&
    isRuntimeNumber(value.worktreeLines) &&
    isRuntimeNumber(value.headStart) &&
    isRuntimeNumber(value.headLines) &&
    isRuntimeString(value.cl);
}

export function isChunkDiffRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & ChunkDiffRecord {
  return isChunkRecord(value) && value.kind === "chunk";
}

export function isMaterializedFileRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & MaterializedFileRecord {
  if (!isRecord(value)) {
    return false;
  }
  return isRuntimeString(value.path) &&
    isRuntimeString(value.cl) &&
    isRuntimeString(value.action) &&
    isRuntimeString(value.type) &&
    isRuntimeBoolean(value.binary) &&
    (value.schemaVersion === 1 || value.schemaVersion === SCHEMA_VERSION) &&
    (value.base === null || isRuntimeString(value.base)) &&
    (value.post === null || isRuntimeString(value.post)) &&
    (value.baseSize === undefined || value.baseSize === null || isRuntimeNumber(value.baseSize)) &&
    (value.postSize === undefined || value.postSize === null || isRuntimeNumber(value.postSize)) &&
    (value.baseSha === undefined || value.baseSha === null || isRuntimeString(value.baseSha)) &&
    (value.postSha === undefined || value.postSha === null || isRuntimeString(value.postSha));
}

export function groupChangelists(files: FileDiffRecord[], pendingChangelists: Iterable<string> = []): ChangelistGroup[] {
  const grouped = new Map<string, FileDiffRecord[]>();
  for (const file of files) {
    const cl = file.cl ?? "default";
    grouped.set(cl, [...grouped.get(cl) ?? [], file]);
  }
  if (!grouped.has("default")) {
    grouped.set("default", []);
  }
  for (const cl of pendingChangelists) {
    if (!grouped.has(cl)) {
      grouped.set(cl, []);
    }
  }
  return [...grouped]
    .sort(([left], [right]) => left.localeCompare(right))
    .map(([cl, groupFiles]) => ({
      cl,
      files: [...groupFiles].sort((left, right) => left.path.localeCompare(right.path)),
    }));
}

export function sodaActionDecoration(action: string): ActionDecoration {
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
    case "move":
      return {
        label: "move",
        icon: "diff-renamed",
        color: "gitDecoration.renamedResourceForeground",
        strikeThrough: false,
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

export function formatBinarySummary(filePath: string, materialized: MaterializedFileRecord): string {
  return [
    `soda binary change: ${filePath}`,
    "",
    `Changelist: ${materialized.cl}`,
    `Action: ${materialized.action}`,
    `Type: ${materialized.type}`,
    "",
    "Base:",
    `  Size: ${formatBinaryValue(materialized.baseSize, "bytes")}`,
    `  ${digestLabel(materialized.baseSha)}: ${formatBinaryValue(materialized.baseSha)}`,
    "",
    "Post:",
    `  Size: ${formatBinaryValue(materialized.postSize, "bytes")}`,
    `  ${digestLabel(materialized.postSha)}: ${formatBinaryValue(materialized.postSha)}`,
    "",
    "Binary file content is not rendered as text. Metadata comes from sd materialize.",
  ].join("\n");
}

export function findChunkAt(
  chunks: readonly ChunkRecord[],
  filePath: string,
  line: number,
  caseInsensitive = false,
): ChunkRecord | undefined {
  const target = normalizeRepoPath(filePath, caseInsensitive);
  return chunks.find((chunk) => {
    if (normalizeRepoPath(chunk.path, caseInsensitive) !== target) {
      return false;
    }
    const start = chunk.worktreeStart;
    const end = chunk.worktreeStart + Math.max(chunk.worktreeLines, 1) - 1;
    return start <= line && line <= end;
  });
}

export function chunkSpec(filePath: string, chunk: ChunkRecord): string {
  const end = chunk.worktreeStart + Math.max(chunk.worktreeLines, 1) - 1;
  return `${filePath}:${chunk.worktreeStart}-${end}`;
}

export function formatSdFailure(stdout: string, stderr: string, code: number | null): string {
  const trimmedStdout = stdout.trim();
  if (trimmedStdout) {
    try {
      const envelope = parseSdEnvelope(trimmedStdout);
      if (!envelope.ok) {
        return envelope.hint ? `${envelope.error} (${envelope.hint})` : envelope.error;
      }
    } catch {
      // Fall back to stderr or raw stdout when sd did not emit a JSON envelope.
    }
  }
  const trimmedStderr = stderr.trim();
  if (trimmedStderr) {
    return trimmedStderr;
  }
  if (trimmedStdout) {
    return trimmedStdout;
  }
  return `sd exited with code ${code ?? "unknown"}.`;
}

export function isPathInsideRoot(rootPath: string, targetPath: string, caseInsensitive = false): boolean {
  const normalizedRoot = normalizeFsPath(rootPath, caseInsensitive);
  const normalizedTarget = normalizeFsPath(targetPath, caseInsensitive);
  if (!normalizedRoot || !normalizedTarget) {
    return false;
  }
  if (normalizedTarget === normalizedRoot) {
    return true;
  }
  const prefix = normalizedRoot.endsWith("/") ? normalizedRoot : `${normalizedRoot}/`;
  return normalizedTarget.startsWith(prefix);
}

export function encodeMaterializedUriPath(filePath: string): string {
  const normalized = filePath.replace(/\\/g, "/").replace(/^\/+/, "");
  return `/${normalized.split("/").map((segment) => encodeURIComponent(segment)).join("/")}`;
}

export function decodeMaterializedUriPath(uriPath: string): string {
  const trimmed = uriPath.replace(/^\/+/, "");
  if (!trimmed) {
    return "";
  }
  return trimmed.split("/").map((segment) => decodeURIComponent(segment)).join("/");
}

export class RefreshScheduler {
  private timer: ReturnType<typeof setTimeout> | undefined;
  private inFlight: Promise<void> | undefined;
  private dirty = false;
  private dirtyImmediate = false;
  private disposed = false;
  private readonly waiters: Array<() => void> = [];

  constructor(
    private readonly run: () => Promise<void>,
    private readonly debounceMs: number,
  ) {}

  schedule(immediate = false): void {
    if (this.disposed) {
      return;
    }
    if (this.inFlight) {
      this.dirty = true;
      this.dirtyImmediate = this.dirtyImmediate || immediate;
      return;
    }
    if (immediate) {
      this.clearTimer();
      void this.startRun();
      return;
    }
    this.clearTimer();
    this.timer = setTimeout(() => {
      this.timer = undefined;
      if (!this.disposed) {
        void this.startRun();
      }
    }, this.debounceMs);
  }

  runNow(): Promise<void> {
    if (this.disposed) {
      return Promise.resolve();
    }
    return new Promise<void>((resolve) => {
      this.waiters.push(resolve);
      this.schedule(true);
    });
  }

  dispose(): void {
    this.disposed = true;
    this.dirty = false;
    this.dirtyImmediate = false;
    this.clearTimer();
    this.flushWaiters();
  }

  private async startRun(): Promise<void> {
    if (this.disposed || this.inFlight) {
      return;
    }
    const runPromise = (async () => {
      try {
        await this.run();
      } finally {
        this.inFlight = undefined;
        if (this.disposed) {
          this.flushWaiters();
          return;
        }
        if (this.dirty) {
          const immediate = this.dirtyImmediate;
          this.dirty = false;
          this.dirtyImmediate = false;
          if (immediate) {
            void this.startRun();
          } else {
            this.schedule(false);
          }
          return;
        }
        this.flushWaiters();
      }
    })();
    this.inFlight = runPromise;
    await runPromise;
  }

  private clearTimer(): void {
    if (this.timer !== undefined) {
      clearTimeout(this.timer);
      this.timer = undefined;
    }
  }

  private flushWaiters(): void {
    while (this.waiters.length > 0) {
      this.waiters.shift()?.();
    }
  }
}

export class MaterializeCache<T> {
  private readonly entries = new Map<string, Promise<T>>();

  // Cap cache size to keep memory bounded in long-lived VS Code sessions.
  constructor(private readonly maxEntries = 64) {}

  getOrLoad(cl: string, filePath: string, loader: () => Promise<T>): Promise<T> {
    const key = this.key(cl, filePath);
    const existing = this.entries.get(key);
    if (existing) {
      this.entries.delete(key);
      this.entries.set(key, existing);
      return existing;
    }
    const pending = Promise.resolve().then(loader).catch((error) => {
      if (this.entries.get(key) === pending) {
        this.entries.delete(key);
      }
      throw error;
    });
    this.entries.set(key, pending);
    while (this.entries.size > this.maxEntries) {
      const oldestKey = this.entries.keys().next().value;
      if (oldestKey === undefined) {
        break;
      }
      this.entries.delete(oldestKey);
    }
    return pending;
  }

  invalidatePath(filePath: string): void {
    const suffix = `\0${filePath}`;
    for (const key of [...this.entries.keys()]) {
      if (key.endsWith(suffix)) {
        this.entries.delete(key);
      }
    }
  }

  invalidateAll(): void {
    this.entries.clear();
  }

  private key(cl: string, filePath: string): string {
    return `${cl}\0${filePath}`;
  }
}

/** True when sd cannot operate here. The VS Code host must stop later soda work. */
export function isSodaIneligibleWorkspaceError(message: string): boolean {
  return message.includes("not in a git repository") ||
    message.includes("not a soda workspace");
}

function isSdSuccessEnvelope<TUnparsed>(value: TUnparsed): value is TUnparsed & SdSuccessEnvelope {
  if (!isRecord(value)) {
    return false;
  }
  return value.ok === true &&
    isRuntimeString(value.command) &&
    value.schemaVersion === SCHEMA_VERSION &&
    isRuntimeNumber(value.timingMs) &&
    Object.prototype.hasOwnProperty.call(value, "data");
}

function isSdErrorEnvelope<TUnparsed>(value: TUnparsed): value is TUnparsed & SdErrorEnvelope {
  if (!isRecord(value)) {
    return false;
  }
  return value.ok === false &&
    isRuntimeString(value.command) &&
    value.schemaVersion === SCHEMA_VERSION &&
    isRuntimeNumber(value.timingMs) &&
    isRuntimeString(value.error) &&
    (value.hint === undefined || isRuntimeString(value.hint));
}

function digestLabel(sha: string | null | undefined): string {
  if (!sha) {
    return "Digest";
  }
  if (/^[0-9a-f]{64}$/i.test(sha)) {
    return "SHA-256";
  }
  if (/^[0-9a-f]{40}$/i.test(sha)) {
    return "SHA-1";
  }
  return "Digest";
}

function normalizeRepoPath(filePath: string, caseInsensitive: boolean): string {
  const normalized = filePath.replace(/\\/g, "/").replace(/^\.\//, "");
  return caseInsensitive ? normalized.toLowerCase() : normalized;
}

function normalizeFsPath(filePath: string, caseInsensitive: boolean): string {
  const normalized = filePath.replace(/\\/g, "/").replace(/\/+$/, "");
  return caseInsensitive ? normalized.toLowerCase() : normalized;
}

function formatBinaryValue(value: number | string | null | undefined, suffix = ""): string {
  if (value === null || value === undefined) {
    return "not available";
  }
  return suffix ? `${value} ${suffix}` : String(value);
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null;
}
