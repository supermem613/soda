import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { readHeadDirect } from "../git/head.js";
import { withLock } from "./locks.js";
import { ensureDir, streamsPath } from "./paths.js";
import { SodaError } from "../errors.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { Stream, StreamPrMetadata, StreamTipHistoryEntry, StreamsState } from "../domain/types.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

const STREAMS_SCHEMA_VERSION = 4 as const;

type LegacyStreamsState = Partial<StreamsState> & {
  version?: number;
  schemaVersion?: number;
  bindings?: unknown;
  current?: unknown;
  defaultBranch?: unknown;
  defaultBranchRef?: unknown;
  defaultBinding?: unknown;
  defaultStreamBinding?: unknown;
};

function createStream(name = DEFAULT_STREAM): Stream {
  return {
    name,
    createdAt: new Date(0).toISOString(),
    remote: undefined,
    remoteBranch: undefined,
    lastPushedTip: undefined,
  };
}

export interface ReadStreamsOptions {
  ensureDefaultStream?: boolean;
  wtName?: string;
  migrate?: boolean;
}

export interface StreamsFileInspection {
  filePath: string;
  parsed: LegacyStreamsState | null;
  legacySchemaVersion: number | null;
}

export interface RepairStreamsStateOptions {
  wtName?: string;
  repoRoot?: string;
  headRef?: string | null;
  upstreamRef?: string | null;
  ensureDefaultStream?: boolean;
  repairCurrent?: boolean;
}

function emptyStreams(wtName?: string, ensureDefaultStream = true): StreamsState {
  return {
    schemaVersion: STREAMS_SCHEMA_VERSION,
    streams: ensureDefaultStream ? { [DEFAULT_STREAM]: createStream(DEFAULT_STREAM) } : {},
    current: { [(wtName ?? "main")]: DEFAULT_STREAM },
  };
}

function hasLegacyStreamsLayout(state: LegacyStreamsState): boolean {
  return (
    Object.prototype.hasOwnProperty.call(state, "bindings") ||
    Object.prototype.hasOwnProperty.call(state, "defaultBinding") ||
    Object.prototype.hasOwnProperty.call(state, "defaultStreamBinding") ||
    Object.prototype.hasOwnProperty.call(state, "defaultBranch") ||
    Object.prototype.hasOwnProperty.call(state, "defaultBranchRef") ||
    (isObjectOrNull(state.streams) && state.streams !== null && !Array.isArray(state.streams)) ||
    (isObjectOrNull(state.current) && state.current !== null && !Array.isArray(state.current))
  );
}

function detectLegacyStreamsSchema(state: LegacyStreamsState | null): number | null {
  if (!state || !isObjectOrNull(state) || Array.isArray(state)) {
    return null;
  }
  if (isRuntimeNumber(state.schemaVersion)) {
    if (state.schemaVersion !== STREAMS_SCHEMA_VERSION) {
      return state.schemaVersion;
    }
    return Object.prototype.hasOwnProperty.call(state, "version") ? 2 : null;
  }
  if (isRuntimeNumber(state.version)) {
    return state.version === STREAMS_SCHEMA_VERSION ? null : state.version;
  }
  return hasLegacyStreamsLayout(state) ? 2 : null;
}

export function inspectStreamsFile(workspaceDir: string): StreamsFileInspection {
  const filePath = streamsPath(workspaceDir);
  if (!fs.existsSync(filePath)) {
    return { filePath, parsed: null, legacySchemaVersion: null };
  }
  const parsed = /* SAFETY: asserted as LegacyStreamsState. */ JSON.parse(fs.readFileSync(filePath, "utf8")) as LegacyStreamsState;
  return { filePath, parsed, legacySchemaVersion: detectLegacyStreamsSchema(parsed) };
}

function writeJsonAtomic<TUnparsed>(p: string, value: TUnparsed): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

function isRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value);
}

function asRecord<TUnparsed>(value: TUnparsed) {
  return isRecord(value) ? value : null;
}

function asString<TUnparsed>(value: TUnparsed): string | null {
  return isRuntimeString(value) ? value : null;
}

function normalizeTipHistory<TUnparsed>(value: TUnparsed): StreamTipHistoryEntry[] | undefined {
  if (!Array.isArray(value)) {
    return undefined;
  }
  const entries: StreamTipHistoryEntry[] = [];
  for (const item of value) {
    const record = asRecord(item);
    if (!record) {
      continue;
    }
    const at = asString(record.at);
    const op = asString(record.op);
    const newTip = asString(record.newTip);
    if (!at || !op || !newTip) {
      continue;
    }
    const entry: StreamTipHistoryEntry = { at, op, newTip };
    const oldTip = asString(record.oldTip);
    if (oldTip !== null) {
      entry.oldTip = oldTip;
    }
    entries.push(entry);
  }
  return entries;
}

function normalizeTargetSource<TUnparsed>(value: TUnparsed): StreamPrMetadata["targetSource"] {
  if (value === "explicit" || value === "repo-default" || value === "provider") {
    return /* SAFETY: asserted as StreamPrMetadata["targetSource"]. */ value as StreamPrMetadata["targetSource"];
  }
  return undefined;
}

function normalizeBranchRef(ref: string | null | undefined): string | null {
  if (!ref) {
    return null;
  }
  const trimmed = ref.trim();
  if (!trimmed) {
    return null;
  }
  if (trimmed.startsWith("refs/heads/")) {
    return trimmed.slice("refs/heads/".length);
  }
  if (trimmed.startsWith("refs/remotes/")) {
    const rest = trimmed.slice("refs/remotes/".length);
    const slashIndex = rest.indexOf("/");
    return slashIndex >= 0 ? rest.slice(slashIndex + 1) : rest;
  }
  return trimmed;
}

function bindingStreamName<TUnparsed>(value: TUnparsed): string | null {
  if (isRuntimeString(value)) {
    return value;
  }
  const record = asRecord(value);
  if (!record) {
    return null;
  }
  return asString(record.stream) ?? asString(record.streamName) ?? asString(record.name);
}

function normalizeStringRecord<TUnparsed>(value: TUnparsed) {
  const result: Record<string, string> = {};
  const record = asRecord(value);
  if (!record) {
    return result;
  }
  for (const [key, entry] of Object.entries(record)) {
    const streamName = bindingStreamName(entry);
    if (streamName) {
      result[key] = streamName;
    }
  }
  return result;
}

function normalizePrMetadata<TUnparsed>(value: TUnparsed): StreamPrMetadata | undefined {
  const record = asRecord(value);
  if (!record) {
    return undefined;
  }
  const targetSource = Object.prototype.hasOwnProperty.call(record, "targetSource")
    ? normalizeTargetSource(record.targetSource)
    : undefined;
  const pr: StreamPrMetadata = {
    provider: asString(record.provider) ?? undefined,
    id: asString(record.id) ?? undefined,
    url: asString(record.url) ?? undefined,
    targetRef: asString(record.targetRef) ?? undefined,
    targetSource,
    sourceRef: asString(record.sourceRef) ?? undefined,
    baseTip: asString(record.baseTip) ?? undefined,
    lastSeenRemoteTip: asString(record.lastSeenRemoteTip) ?? undefined,
    status: asString(record.status) ?? undefined,
    completionStrategy: asString(record.completionStrategy) ?? undefined,
    boundAt: asString(record.boundAt) ?? undefined,
    updatedAt: asString(record.updatedAt) ?? undefined,
  };
  return Object.values(pr).some((field) => field !== undefined) ? pr : undefined;
}

function normalizeStream<TUnparsed>(name: string, value: TUnparsed): Stream {
  const empty: JsonObject = {};
  const record = asRecord(value) ?? empty;
  const pr = normalizePrMetadata(record.pr);
  const stream: Stream = {
    name,
    createdAt: asString(record.createdAt) ?? new Date(0).toISOString(),
    tip: asString(record.tip) ?? undefined,
    tipHistory: normalizeTipHistory(record.tipHistory),
    remote: asString(record.remote) ?? undefined,
    remoteBranch: asString(record.remoteBranch) ?? undefined,
    lastPushedTip: asString(record.lastPushedTip) ?? undefined,
  };
  if (pr) {
    stream.pr = pr;
  }
  return stream;
}

function collectCurrentPointers(parsed: LegacyStreamsState) {
  const direct = normalizeStringRecord(parsed.current);
  if (Object.keys(direct).length > 0) {
    return direct;
  }
  return normalizeStringRecord(parsed.bindings);
}

function deriveDefaultBranch(parsed: LegacyStreamsState, options: RepairStreamsStateOptions): string | undefined {
  const directBranch =
    asString(parsed.defaultBranch) ??
    asString(parsed.defaultBranchRef) ??
    asString(asRecord(parsed.defaultBinding)?.branch) ??
    asString(asRecord(parsed.defaultBinding)?.branchRef) ??
    asString(asRecord(parsed.defaultStreamBinding)?.branch) ??
    asString(asRecord(parsed.defaultStreamBinding)?.branchRef);
  if (directBranch) {
    return normalizeBranchRef(directBranch) ?? undefined;
  }

  const bindings = asRecord(parsed.bindings);
  if (bindings) {
    const defaultBinding = asRecord(bindings.default) ?? asRecord(bindings[DEFAULT_STREAM]);
    const branchFromBinding =
      asString(defaultBinding?.branch) ??
      asString(defaultBinding?.branchRef) ??
      asString(defaultBinding?.ref);
    if (branchFromBinding) {
      return normalizeBranchRef(branchFromBinding) ?? undefined;
    }
  }

  const headRef = options.headRef ?? (options.repoRoot ? readHeadDirect(options.repoRoot).ref : null) ?? options.upstreamRef;
  if (headRef) {
    return normalizeBranchRef(headRef) ?? undefined;
  }
  return undefined;
}

function migrateLegacyStreamsState(parsed: LegacyStreamsState, options: RepairStreamsStateOptions): StreamsState {
  const state: StreamsState = {
    schemaVersion: STREAMS_SCHEMA_VERSION,
    streams: {},
    current: {},
  };

  const parsedStreams = asRecord(parsed.streams);
  if (parsedStreams) {
    for (const [name, value] of Object.entries(parsedStreams)) {
      state.streams[name] = normalizeStream(name, value);
    }
  }
  if (!state.streams[DEFAULT_STREAM]) {
    state.streams[DEFAULT_STREAM] = createStream(DEFAULT_STREAM);
  }

  const current = collectCurrentPointers(parsed);
  state.current = current;
  if (options.wtName && state.current[options.wtName] === undefined) {
    state.current[options.wtName] = DEFAULT_STREAM;
  }

  const defaultBranch = deriveDefaultBranch(parsed, options);
  if (defaultBranch) {
    state.defaultBranch = defaultBranch;
  }
  return state;
}

function repairStreamsStateInternal(state: StreamsState, options: RepairStreamsStateOptions): StreamsState {
  state.schemaVersion = STREAMS_SCHEMA_VERSION;
  state.streams = state.streams ?? {};
  state.current = state.current ?? {};
  for (const stream of Object.values(state.streams)) {
    const pr = normalizePrMetadata(stream.pr);
    if (pr) {
      stream.pr = pr;
    } else {
      delete stream.pr;
    }
  }
  if (options.ensureDefaultStream ?? true) {
    if (!state.streams[DEFAULT_STREAM]) {
      state.streams[DEFAULT_STREAM] = createStream(DEFAULT_STREAM);
    }
  }
  if (options.repairCurrent && options.wtName && state.current[options.wtName] === undefined) {
    state.current[options.wtName] = DEFAULT_STREAM;
  }
  if (!state.defaultBranch) {
    const defaultBranch = deriveDefaultBranch(/* SAFETY: asserted as LegacyStreamsState. */ state as LegacyStreamsState, options);
    if (defaultBranch) {
      state.defaultBranch = defaultBranch;
    }
  }
  return state;
}

export function repairStreamsState(state: StreamsState, options: RepairStreamsStateOptions = {}): StreamsState {
  return repairStreamsStateInternal(state, options);
}

/**
 * Read the stream registry. The `default` stream is always present, even on a
 * fresh repo whose `streams.json` does not yet exist. Stream state is user-owned
 * intent, so a corrupt file fails loud rather than silently resetting.
 *
 * Older stores fail loudly and point at `sd doctor fix`. The doctor
 * owns explicit migration to schemaVersion 3 so old and new stream formats never
 * coexist silently during normal command execution.
 */
export function readStreams(workspaceDir: string, options: ReadStreamsOptions = {}): StreamsState {
  const ensureDefaultStream = options.ensureDefaultStream ?? true;
  const migrate = options.migrate ?? false;
  const p = streamsPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return repairStreamsState(emptyStreams(options.wtName, ensureDefaultStream), {
      wtName: options.wtName,
      ensureDefaultStream,
      repairCurrent: false,
    });
  }
  let parsed: LegacyStreamsState;
  try {
    parsed = /* SAFETY: asserted as LegacyStreamsState. */ JSON.parse(fs.readFileSync(p, "utf8")) as LegacyStreamsState;
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${(/* SAFETY: asserted as Error. */ err as Error).message}). ` +
        `Restore from backup or delete it manually to reset; soda will not silently overwrite it.`,
    );
  }
  const loadedSchemaVersion = detectLegacyStreamsSchema(parsed);
  if (loadedSchemaVersion === null) {
    const state = repairStreamsState(/* SAFETY: asserted as StreamsState. */ parsed as StreamsState, {
      wtName: options.wtName,
      ensureDefaultStream,
      repairCurrent: false,
    });
    return state;
  }
  if (loadedSchemaVersion >= 1 && loadedSchemaVersion < STREAMS_SCHEMA_VERSION) {
    if (!migrate) {
      throw new SodaError({
        sdMessage: `soda: workspace streams.json uses legacy schema version ${loadedSchemaVersion}.`,
        hint: "Run `sd doctor fix` to migrate the stream store before running other commands.",
      });
    }
    const next = migrateLegacyStreamsState(parsed, {
      wtName: options.wtName,
      ensureDefaultStream,
      repairCurrent: true,
    });
    repairStreamsStateInternal(next, {
      wtName: options.wtName,
      ensureDefaultStream,
      repairCurrent: true,
    });
    if (migrate) {
      writeJsonAtomic(p, next);
    }
    return next;
  }
  throw new SodaError({
    sdMessage: `soda: workspace streams.json is schema version ${loadedSchemaVersion ?? "unknown"}, but this soda speaks version ${STREAMS_SCHEMA_VERSION}.`,
    hint: "Upgrade soda; it will not silently drop stream bindings it cannot read.",
  });
}

/** The active stream for a worktree; an explicit current binding is required. */
export function currentStream(state: StreamsState, wtName: string): string {
  const streamName = state.current[wtName];
  if (streamName === undefined) {
    throw new Error(
      `workspace stream current binding for worktree ${wtName} is missing; schema ${state.schemaVersion} requires an explicit current entry`,
    );
  }
  return streamName;
}

export async function mutateStreams(
  workspaceDir: string,
  fn: (state: StreamsState) => StreamsState | void,
): Promise<StreamsState> {
  return withLock(workspaceDir, async () => {
    const cur = readStreams(workspaceDir);
    const next = fn(cur) ?? cur;
    next.schemaVersion = STREAMS_SCHEMA_VERSION;
    writeJsonAtomic(streamsPath(workspaceDir), next);
    return next;
  });
}

export function reviewRef(name: string | null | undefined): string | undefined {
  if (!name) {
    return undefined;
  }
  return name.startsWith("refs/") ? name : `refs/heads/${name}`;
}

export function updateStreamPrBinding(
  stream: Stream,
  sourceBranch: string,
  defaultBranch: string | undefined,
  observedRemoteTip: string | undefined,
  explicitTarget?: string,
): void {
  const now = new Date().toISOString();
  const existingTargetRef = stream.pr?.targetRef;
  const targetRef = explicitTarget === undefined
    ? existingTargetRef ?? reviewRef(defaultBranch ?? "main")
    : reviewRef(explicitTarget);
  const targetSource = explicitTarget === undefined
    ? existingTargetRef === undefined ? "repo-default" : stream.pr?.targetSource
    : "explicit";
  stream.pr = {
    ...stream.pr,
    sourceRef: reviewRef(sourceBranch),
    targetRef,
    targetSource,
    lastSeenRemoteTip: observedRemoteTip ?? stream.pr?.lastSeenRemoteTip,
    boundAt: stream.pr?.boundAt ?? now,
    updatedAt: now,
  };
}

export function recordTipHistory(stream: Stream, op: string, newTip: string, oldTip: string | null | undefined = stream.tip): void {
  const history = stream.tipHistory ?? [];
  history.push({ at: new Date().toISOString(), op, oldTip: oldTip ?? null, newTip });
  stream.tipHistory = history.slice(-25);
}
