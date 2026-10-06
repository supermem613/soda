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
  type?: string;
  auto?: boolean;
}

export interface StatusSnapshot {
  files: StatusOpenedFile[];
}

export interface ChunkDiffRecord {
  kind: "chunk";
  path: string;
  index: number;
  worktreeStart: number;
  worktreeLines: number;
  headStart: number;
  headLines: number;
  cl: string;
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
    (value.type === undefined || isRuntimeString(value.type)) &&
    (value.auto === undefined || isRuntimeBoolean(value.auto));
}

export function isStatusSnapshot<TUnparsed>(value: TUnparsed): value is TUnparsed & StatusSnapshot {
  if (!isRecord(value)) {
    return false;
  }
  return Array.isArray(value.files) && value.files.every(isStatusOpenedFile);
}

/** Map a status opened file into the list shape the SCM tree already consumes. */
export function fileDiffFromStatus(file: StatusOpenedFile): FileDiffRecord {
  return {
    kind: "file",
    path: file.path,
    action: file.action,
    cl: file.cl,
    oldPath: file.path,
    newPath: file.path,
    format: "status",
    additions: 0,
    deletions: 0,
    diff: "",
  };
}

export function isChunkDiffRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & ChunkDiffRecord {
  if (!isRecord(value)) {
    return false;
  }
  return value.kind === "chunk" &&
    isRuntimeString(value.path) &&
    isRuntimeNumber(value.index) &&
    isRuntimeNumber(value.worktreeStart) &&
    isRuntimeNumber(value.worktreeLines) &&
    isRuntimeNumber(value.headStart) &&
    isRuntimeNumber(value.headLines) &&
    isRuntimeString(value.cl);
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
    `  SHA-1: ${formatBinaryValue(materialized.baseSha)}`,
    "",
    "Post:",
    `  Size: ${formatBinaryValue(materialized.postSize, "bytes")}`,
    `  SHA-1: ${formatBinaryValue(materialized.postSha)}`,
    "",
    "Binary file content is not rendered as text. Metadata comes from sd materialize.",
  ].join("\n");
}

export function findChunkAt(chunks: readonly ChunkDiffRecord[], filePath: string, line: number): ChunkDiffRecord | undefined {
  return chunks.find((chunk) => {
    if (chunk.path !== filePath) {
      return false;
    }
    const start = chunk.worktreeStart;
    const end = chunk.worktreeStart + Math.max(chunk.worktreeLines, 1) - 1;
    return start <= line && line <= end;
  });
}

export function chunkSpec(filePath: string, chunk: ChunkDiffRecord): string {
  const end = chunk.worktreeStart + Math.max(chunk.worktreeLines, 1) - 1;
  return `${filePath}:${chunk.worktreeStart}-${end}`;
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

function formatBinaryValue(value: number | string | null | undefined, suffix = ""): string {
  if (value === null || value === undefined) {
    return "not available";
  }
  return suffix ? `${value} ${suffix}` : String(value);
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null;
}
