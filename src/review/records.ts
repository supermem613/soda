import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";
export type VdiffRecord = JsonObject;

export interface VdiffMetaRecord {
  kind: "meta";
  head?: string;
  [key: string]: JsonValue | undefined;
}

interface VdiffFileContent {
  kind: "inline";
  content: string;
  path: string;
  encoding: string;
  sha256: string;
  size: number;
  [key: string]: JsonValue | undefined;
}

interface VdiffFileSource {
  kind: string;
  formatVersion: number;
  origin: string;
  producedAt: string;
  [key: string]: JsonValue | undefined;
}

interface VdiffFileContext {
  recordIndex: number;
  workspacePath: string;
  depotPath: string;
  action: string;
  type: string;
  [key: string]: JsonValue | undefined;
}

export interface VdiffChunkDisplayRange {
  worktreeStart: number;
  worktreeLines: number;
  [key: string]: JsonValue | undefined;
}

export interface VdiffFileRecord {
  kind: "file";
  path?: string;
  action?: string;
  cl?: string;
  oldPath?: string;
  newPath?: string;
  format?: string;
  additions?: number;
  deletions?: number;
  diff?: string;
  type?: string;
  ocd?: string;
  depotSpec?: string;
  baseRev?: string | null;
  mappedSpec?: string;
  orig?: VdiffFileContent;
  changed?: VdiffFileContent;
  oldContent?: string;
  newContent?: string;
  source?: VdiffFileSource;
  readOnly?: boolean;
  context?: VdiffFileContext;
  [key: string]: JsonValue | undefined;
}

export interface VdiffChunkRecord {
  kind: "chunk";
  path: string;
  index: number;
  worktreeStart: number;
  worktreeLines: number;
  headStart: number;
  headLines: number;
  regionId?: string;
  regionRef?: string;
  sourceToken?: string;
  status?: "resolved" | "unresolved";
  claims?: Array<{ id: string; cl: string }>;
  displayRanges?: Record<string, VdiffChunkDisplayRange>;
  cl: string | null;
  [key: string]: JsonValue | undefined;
}

export interface VdiffMergeRecord {
  kind: "merge";
  path: string;
  cl: string[];
  currentRef: string | null;
  currentName: string | null;
  otherRef: string | null;
  otherName: string | null;
  base: string | null;
  current: string | null;
  other: string | null;
  result: string | null;
  total: number;
  unresolved: number;
  [key: string]: JsonValue | undefined;
}

export interface VdiffMergeChunkRecord {
  kind: "mergeChunk";
  path: string;
  chunk: string;
  ordinal: number;
  currentRef: string | null;
  currentName: string | null;
  otherRef: string | null;
  otherName: string | null;
  base: string | null;
  current: string | null;
  other: string | null;
  status: "resolved" | "unresolved";
  accepted: string | null;
  [key: string]: JsonValue | undefined;
}

export type NormalizedVdiffRecord =
  | VdiffMetaRecord
  | VdiffFileRecord
  | VdiffChunkRecord
  | VdiffMergeRecord
  | VdiffMergeChunkRecord;

const VDIF_RECORD_KINDS: ReadonlySet<NormalizedVdiffRecord["kind"]> = new Set([
  "meta",
  "file",
  "chunk",
  "merge",
  "mergeChunk",
]);

export function classifyVdiffRecord<TUnparsed>(record: TUnparsed): NormalizedVdiffRecord["kind"] | undefined {
  if (!isObjectOrNull(record) || record === null) {
    return undefined;
  }

  const kind = (/* SAFETY: asserted as { kind?: unknown }. */ record as { kind?: unknown }).kind;
  return isRuntimeString(kind) && VDIF_RECORD_KINDS.has(/* SAFETY: asserted as NormalizedVdiffRecord["kind"]. */ kind as NormalizedVdiffRecord["kind"])
    ? (/* SAFETY: asserted as NormalizedVdiffRecord["kind"]. */ kind as NormalizedVdiffRecord["kind"])
    : undefined;
}
