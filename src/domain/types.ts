import type { JsonObject, JsonValue } from "./json.js";
import type { OwnershipCheckpoint, OwnershipTransition } from "../chunks/checkpoint.js";

export type OpenAction = "edit" | "add" | "delete" | "branch" | "integrate";

export type SdDiffAction = OpenAction;
export type SdDiffType = "text" | "binary" | string;

export interface SdDiffContentReference {
  [key: string]: JsonValue | undefined;
  kind: "inline" | "path" | "opaque" | "bundleRef";
  content?: string | null;
  path?: string;
  ref?: string;
  encoding?: "utf8" | "base64";
  sha256?: string;
  size?: number;
}

export interface SdDiffSourceMetadata {
  kind?: "dpk-manifest" | "sd-diff" | "unified-patch";
  formatVersion?: number;
  origin?: string;
  producedAt?: string;
  [key: string]: JsonValue | undefined;
}

export interface SdDiffContext {
  recordIndex?: number;
  seqNo?: string;
  manifestVersion?: number;
  [key: string]: JsonValue | undefined;
}

export interface SdDiffChunkOwnershipMetadata {
  path?: string;
  index?: number;
  worktreeStart?: number;
  worktreeLines?: number;
  headStart?: number;
  headLines?: number;
  cl?: string;
}

/**
 * Canonical first-class sd diff change-bundle record. The full-content payload is
 * carried explicitly so a DPK manifest can be represented losslessly as JSON
 * without depending on derived unified-patch text.
 */
export interface SdDiffChangeBundleRecord {
  action: SdDiffAction;
  type: SdDiffType;
  ocd: string;
  depotSpec: string;
  baseRev: number | null;
  mappedSpec?: string;
  orig?: SdDiffContentReference | null;
  changed?: SdDiffContentReference | null;
  diff?: SdDiffContentReference | null;
  source?: SdDiffSourceMetadata;
  readOnly?: boolean;
  context?: SdDiffContext;
  chunkOwnership?: SdDiffChunkOwnershipMetadata | null;
  contentRefs?: Record<string, SdDiffContentReference>;
  passthrough?: JsonObject;
}

export interface OpenedFile {
  workspacePath: string;
  depotPath: string;
  action: OpenAction;
  type: string;
  haveRev: string;
  openedAt: string;
  /**
   * True when this entry was created by auto-discovery from git status,
   * not by an explicit sd edit/add/delete. Auto entries live exclusively
   * in the default changelist and are cleaned up when the underlying git
   * change disappears. Promoted to false the moment the user makes any
   * explicit move ("sd edit -c 123 file" or "sd assign -c 123 file").
   */
  auto?: boolean;
}

export interface PendingChangelistBlock {
  op: "submit";
  reason?: string | null;
}

export interface PendingChangelist {
  description: string;
  files: OpenedFile[];
  createdAt: string;
  updatedAt: string;
  blocks?: PendingChangelistBlock[];
}

/**
 * A chunk assignment pins one change segment of a file to a changelist by its
 * HEAD anchor. `headStart`/`headLines` are the segment's pre-image line range
 * in the HEAD blob. soda owns this representation; it is not a git construct.
 */
export interface ChunkAssignment {
  headStart: number;
  headLines: number;
  cl: string;
  /**
   * Content signature of the chunk (pre-image + post-image bytes). When HEAD
   * moves and the position anchor goes stale, the chunk is rebound to the
   * current change segment that uniquely matches this signature. Optional for
   * assignments minted before signatures existed.
   */
  sig?: string;
}

/** Per-file chunk ownership: depot path -> the assignments away from default. */
export type ChunkOwnership = Record<string, ChunkAssignment[]>;

/**
 * A carried conflict, stored as a logical object rather than as worktree marker
 * text (the jj model). When `sd pull` rebases a stream while holding pending
 * work and a carried edit overlaps the rebased base, the three sides are
 * recorded structurally so the conflict can be re-merged against a still-newer
 * base without nesting, and so no side is ever discarded. Each side is the
 * base64 of its bytes, or null when that side does not exist (an add has no
 * `base`; a delete has no `ours`; a delete on the other side has no `theirs`).
 */
/**
 * Who produced a carried conflict. Names the merge path so a surface can explain
 * the conflict and so finalize knows whether a merge transaction must be built.
 */
export type ConflictOrigin =
  | "stream-rebase"
  | "pull"
  | "sync-step"
  | "carry"
  | "branch-divergence"
  | "stream-merge"
  | "sidequest-finish"
  | "sidequest-refresh";

/**
 * Identity of one side of a merge: a ref name (`origin/main`, a stream name, or a
 * short sha), the commit it resolves to, and where it lives. `current` marks the
 * single side the worktree is on. Naming is by IDENTITY, never positional
 * ours/theirs, so a side never flips meaning between operations.
 */
export interface SideRef {
  /** The ref the side is named by: `origin/main`, `feature-a`, or a short sha. */
  ref: string;
  /** Human label for the side, e.g. `stream feature-a` or `origin/main`. */
  name: string;
  /** What kind of ref this is. */
  kind: "stream" | "remote-branch" | "branch" | "commit";
  /** Where the side lives relative to this repo. */
  location: "local" | "remote";
  /** True for exactly one side: the side the worktree is currently on. */
  current: boolean;
  /** Commit the side resolves to. */
  commit: string;
}

export interface CarryConflict {
  /** Repo-relative path of the conflicted file. */
  path: string;
  /** Every changelist that owns chunks of the file (a chunk-split file has more than one). */
  cls: string[];
  /** Merge base: the pre-rebase HEAD blob. null = the file was added (no base). */
  base: string | null;
  /** Our side: the carried pending edit. null = we opened the file for delete. */
  ours: string | null;
  /** Their side: the rebased base blob. null = the rebased base deleted the file. */
  theirs: string | null;
  /**
   * base64 of the marker blob soda wrote into the worktree for this conflict.
   * On a later pull it distinguishes an untouched conflict (re-merge from the
   * stored sides to stay single-level) from one the user has begun editing
   * (their edits are the new truth and must be preserved).
   */
  materialized?: string | null;
  /**
   * True once the worktree markers for this conflict have been flushed. The
   * record is written with `viewFlushed: false` BEFORE the markers and flipped
   * to true AFTER them, so `viewFlushed === false` is the durable signature of a
   * reconcile that crashed between the record write and the marker flush. Heal
   * re-materializes the markers from this record in that case. A completed
   * conflict has `viewFlushed: true`, so a later resolve to the base is treated
   * as a genuine user resolution, not crash residue.
   */
  viewFlushed?: boolean;
  createdAt: string;
  // v2 (additive). Absent on a v1 record written by an older soda.
  /** Which merge path produced this conflict. */
  origin?: ConflictOrigin;
  /** The side the worktree is on ("ours" in git terms), named by identity. */
  currentRef?: SideRef;
  /** The side being merged in ("theirs" in git terms), named by identity. */
  otherRef?: SideRef;
  /** Resolution-cache key over each side's bytes AND file mode (see tripleHash). */
  tripleHash?: string;
  // File modes of each side (e.g. "100644" / "100755"), so accepting a side by
  // ref restores that side's exec bit rather than whatever the worktree defaults
  // to. Absent on a v1 record.
  baseMode?: string | null;
  oursMode?: string | null;
  theirsMode?: string | null;
  // v3 (additive). The per-conflict-region resolution decisions, keyed by the
  // content-addressed chunk id. Absent/empty until a per-chunk resolve records
  // one. The conflict regions themselves are DERIVED on demand from the stored
  // sides (never stored); only the decisions are durable user state.
  decisions?: Record<string, ChunkDecision>;
}

/**
 * What to do with one conflict region (the 3-way sibling of a per-changelist
 * chunk decision). `take-ref` accepts one side by identity; further variants
 * (union, custom bytes) land in a later increment. Stored on `CarryConflict`,
 * keyed by the content-addressed conflict-region id, and applied by `markerBlob3`.
 */
export type ChunkDecision = { kind: "take-ref"; ref: "base" | "ours" | "theirs" };

/**
 * Versioned workspace store for carried conflicts. `version` gates forward
 * evolution: a store written by a newer soda is refused rather than misread.
 * Each version is additive over the last (only optional fields were added): v2
 * added identity/mode/tripleHash fields, v3 added per-chunk `decisions`. Lower
 * stores are migrated by `sd doctor fix` before normal commands read them.
 */
export interface ConflictState {
  version: 1 | 2 | 3;
  conflicts: CarryConflict[];
}

/**
 * One durable, content-addressed conflict resolution: the bytes (and mode) a
 * prior resolve produced for a `tripleHash`. Storing the resolution as data is
 * the moat: the same triple recurring on any later merge auto-applies this entry
 * (rerere) without re-prompting, and the triple is also a portable LLM input and
 * a shareable team cache.
 */
export interface ResolutionCacheEntry {
  /** base64 of the resolved bytes; null = the resolution deletes the file. */
  resolution: string | null;
  /** File mode of the resolution ("100644"/"100755"); null for a delete. */
  mode: string | null;
  /** How the resolution was produced, for auditing: e.g. `take-ref:origin/main`. */
  provenance: string;
  recordedAt: string;
}

/**
 * One durable, content-addressed CHUNK resolution: the side a prior per-chunk
 * resolve accepted for a chunk, keyed by the chunk's content-addressed id (sha1
 * over its three sides). Stored under the `chunk:` cache namespace, distinct from
 * the whole-file `file:` namespace. The accepted side is stored POSITIONALLY
 * (`base`/`ours`/`theirs`) because the chunk id already pins the exact triple, so
 * the positional side deterministically names the same bytes on any later merge
 * whose chunk triple recurs byte-identically. This is the per-chunk moat: a chunk
 * resolved once auto-applies in a later merge even when the whole-file triple
 * differs because some OTHER chunk changed.
 */
export interface ChunkResolutionEntry {
  /** The side the prior resolve accepted for this chunk, positional. */
  ref: "base" | "ours" | "theirs";
  /** How it was produced, for auditing: e.g. `take-chunk-ref:origin/main`. */
  provenance: string;
  recordedAt: string;
}

/**
 * Versioned workspace store mapping a namespaced key (`file:<tripleHash>` for a
 * whole-file resolution, `chunk:<chunkId>` for a per-chunk resolution) -> the
 * resolution that cleared that exact triple. Shared across every worktree of the
 * repo (it lives at the workspace root), so a resolution taught on one stream
 * merge auto-applies on another. v2 is the namespaced-key shape; a v1 store used
 * bare `<tripleHash>` keys and reads as v2 (those bare keys are still looked up).
 * Fail-loud on a higher version: a newer store is never misread by an older soda.
 */
export interface ResolutionCache {
  version: 1 | 2;
  entries: Record<string, ResolutionCacheEntry | ChunkResolutionEntry>;
}

/**
 * A conflicted merge is a durable TRANSACTION, not just per-file conflicts.
 * Without it a resolved merge would finalize as a 1-parent commit and silently
 * drop the merged parent. The sidecar stores exactly what finalize needs to
 * build the correct 2-parent commit and to compare-and-swap a moved remote.
 */
export interface MergeTransaction {
  version: 2;
  id: string;
  origin: ConflictOrigin;
  /** The "ours" tip being merged: the side the worktree is on. */
  currentCommit: string;
  /** The "theirs" tip being merged in. */
  incomingCommit: string;
  /** Merge base of the two tips. null = unrelated histories (refused upstream). */
  base: string | null;
  /**
   * The merged tree built at record time: clean paths combined, conflict paths
   * held at the incoming side as placeholders. Finalize seeds from this DURABLE
   * tree and overlays only the resolved bytes for `conflictPaths`, so a crash
   * between the transaction write and the worktree flush, or a mode-only change,
   * can never finalize the wrong content.
   */
  partialTree: string;
  /** Repo-relative paths that conflicted; finalize overlays their resolved bytes. */
  conflictPaths: string[];
  /** Ref the finalized merge commit advances: refs/sd/streams/<name> or refs/heads/<branch>. */
  targetRef: string;
  /** Binds ownership cleanup and its durable receipt to this merge. */
  ownershipFinalization?: { operationId: string; commit: string };
  /** Remote anchor for the #2 merge. `observedTip` is diagnostic only: finalize
   *  is offline and merges over `incomingCommit`; `sd push` validates the live
   *  remote at publish time. */
  remote?: { name: string; branch: string; observedTip: string };
  /** Stable sidequest identity for sidequest refresh/finish lifecycle cleanup. */
  sidequest?: { name: string; stream: string };
  createdAt: string;
}

export interface PendingState {
  version: 3;
  changelists: Record<string, PendingChangelist>;
  ownership?: Record<string, OwnershipCheckpoint>;
  transition?: OwnershipTransition;
}

export type PendingStateV3 = PendingState;

export interface WorkspaceState {
  version: 1;
  lastKnownHEAD: string | null;
  lastReconcileAt: string | null;
  /**
   * Set by a from-inside sidequest finish that advanced this worktree's origin
   * ref out of band. The origin worktree's HEAD is `to`, but its files are still
   * the pre-finish `from` checkout. The next command in this worktree syncs the
   * checkout to `to` (only when the worktree still matches `from`) and clears
   * this marker. Genuine uncommitted work blocks loudly instead.
   */
  staleCheckout?: StaleCheckout | null;
}

/** Pending origin-worktree refresh recorded by a from-inside sidequest finish. */
export interface StaleCheckout {
  from: string;
  to: string;
}

export type StreamPrTargetSource = "explicit" | "repo-default" | "provider";

export interface StreamPrMetadata {
  provider?: string;
  id?: string;
  url?: string;
  targetRef?: string;
  targetSource?: StreamPrTargetSource;
  sourceRef?: string;
  baseTip?: string;
  lastSeenRemoteTip?: string;
  status?: string;
  completionStrategy?: string;
  boundAt?: string;
  updatedAt?: string;
}

/** A hidden, named line of work. */
export interface Stream {
  name: string;
  createdAt: string;
  /** Commit the stream tip points at; mirrors refs/sd/streams/<name>. */
  tip?: string;
  tipHistory?: StreamTipHistoryEntry[];
  /** Remote the stream publishes to once bound. Default "origin". */
  remote?: string;
  /** Remote branch this stream is bound to; user-chosen, never auto. */
  remoteBranch?: string;
  /** Stream tip soda last published to remoteBranch; the CAS / lease anchor. */
  lastPushedTip?: string;
  /** Provider-neutral PR/review binding anchored to the stream. */
  pr?: StreamPrMetadata;
}

export interface StreamTipHistoryEntry {
  at: string;
  op: string;
  oldTip?: string | null;
  newTip: string;
}

/**
 * The repo-wide stream registry plus the per-worktree current-stream pointer.
 * `current` maps a worktree name to its active stream and is required for the
 * new schema; an absent entry is never treated as the `default` stream.
 * `defaultBranch` records the real git branch the `default` stream re-attaches
 * HEAD to (captured the first time a worktree leaves the default stream).
 */
export interface StreamsState {
  schemaVersion: 4;
  streams: Record<string, Stream>;
  current: Record<string, string>;
  defaultBranch?: string;
}

export type StreamIdentityBindingKind = "default" | "named-stream";

export interface StreamIdentityBinding {
  kind: StreamIdentityBindingKind;
  streamName: string;
  branchRef: string | null;
}

export type StreamIdentityDiagnosticKind =
  | "missing-current-pointer"
  | "missing-stream-entry"
  | "missing-default-binding"
  | "detached-head"
  | "branch-upstream-mismatch"
  | "remote-upstream-mismatch"
  | "named-stream-attached-head";

export interface StreamIdentityDiagnostic {
  kind: StreamIdentityDiagnosticKind;
  message: string;
}

export interface StreamIdentityResolution {
  currentStreamName: string;
  currentStream: string;
  streamName: string;
  canonicalLabel: string;
  storageKey: string;
  binding: StreamIdentityBinding;
  attachedBranchRef: string | null;
  attachedRef: string | null;
  diagnostics: StreamIdentityDiagnostic[];
}

export interface StreamsStateFile extends Omit<StreamsState, "schemaVersion"> {
  version?: number;
  schemaVersion?: number;
}

/**
 * One sidequest: a named, disposable git linked worktree bound 1:1 to a stream.
 * `path`/`wtName` are git's worktree dir and soda's per-worktree state key (both
 * the worktree dir basename). `originWtName` is the worktree that started it (the
 * only one allowed to finish it). `originStream`/`originRef` are where
 * `sd sidequest finish` folds the work back (the `default` stream/branch, or a
 * named stream) and the ref used to measure origin drift. `baseSha` is the fork
 * point. `state` gates prune: `active` until a finish starts; `finishing` once a
 * conflicted (or lease-failed) finish is recorded and awaits resolve + submit
 * before abandon; `orphaned` is terminal: the fold (or abandon) completed and the
 * stream ref + bookkeeping are gone, but the worktree directory could not be
 * removed (e.g. a process cwd pins it). An orphaned husk is reclaimed
 * best-effort at the next `sidequest start` or by `sd doctor fix`. `mergedCommit`
 * is set when the orphan came from a finish, so `list` can tell a merged husk
 * (work is safe) from an abandoned husk (work was discarded).
 */
export interface SidequestEntry {
  name: string;
  path: string;
  wtName: string;
  originWtName: string;
  /**
   * Main repo root of the origin repository (parent of its common `.git`). The
   * backlink that lets `list`/`path`/`abandon` resolve the origin git store,
   * stream registry, and per-worktree state from outside any repo.
   */
  repoRoot: string;
  /**
   * Canonical, path-spelling-independent identity of the origin repo (the
   * root-commit SHA form produced by `repoIdentity`). This is how a sidequest
   * is matched to the repo you are in; `repoRoot` is only a human-readable
   * backlink and must never be compared as a raw path. Optional so entries
   * written before this field can still be read; legacy-registry migration
   * stamps it as entries fold into the global registry, and `sd doctor fix`
   * backfills any entry that predates it.
   */
  repoIdentity?: string;
  stream: string;
  originStream: string;
  originRef: string;
  baseSha: string;
  /** Opaque owner id stored at sidequest start when provided. */
  owner?: string;
  state: "active" | "published" | "finishing" | "orphaned";
  createdAt: string;
  mergedCommit?: string;
  /**
   * Outcome of the best-effort dependency bootstrap run at `sidequest start`:
   * `installed`, `skipped`, or `failed`. Absent on sidequests created before
   * auto-setup existed. Recorded so a failed/interrupted install is visible
   * later instead of only in the one-time start output.
   */
  setup?: "installed" | "skipped" | "failed";
  /**
   * Opaque string key/value bag for skills/agency (session refs, host ids).
   * soda stores and bounds pairs only; it never interprets keys. Absent on
   * pre-metadata entries; read path treats missing as empty. Empty bags are
   * not persisted.
   */
  metadata?: Record<string, string>;
}

/**
 * Workspace-shared sidequest registry, a sibling of `streams.json`. Sidequests
 * are recoverable from git's own worktree list, so unlike streams this is
 * convenience state; it is still versioned and fail-loud so a newer store is
 * never misread.
 */
export interface SidequestRegistry {
  version: 2;
  sidequests: Record<string, SidequestEntry>;
}

/** A v1 per-repo registry entry, before the global move added `repoRoot`. */
export type LegacySidequestEntry = Omit<SidequestEntry, "repoRoot">;

import type { PlatformHost } from "../platform/host.js";
import type { PerfRecorder } from "../platform/perf.js";
import type { GritsModule } from "../grits/loader.js";
import type { JournalLifecycleHook } from "../journal/types.js";

export interface RepoMeta {
  version: 1;
  repoId: string;
  repoPath: string;
  originUrl: string | null;
  firstCommitSha: string | null;
  createdAt: string;
  lastUsed: string;
  clonePrefix: string;
}

/**
 * Records tracked worktree files a command overwrites outside any changelist so
 * the undo engine can capture their pre-command bytes, and settles the before
 * snapshot once auto-discovery has run. rewind is the sole producer of recorded
 * paths today. The undo capture layer owns the concrete implementation.
 */
export interface UndoWorktreeRecorder {
  record(repoRel: string): void;
  entries(): string[];
  settle(): void;
  settled(): boolean;
  failure(): string | undefined;
}

export interface SdGlobalOpts {
  client?: string;
  user?: string;
  port?: string;
  password?: string;
  workingDir?: string;
  host?: PlatformHost;
  journalEventId?: string;
  /**
   * Lifecycle hook results for the command in flight. The command that owns the
   * verb boundary populates this before the runtime writes the journal end
   * record, so the journal records what ran without parsing stdout.
   */
  lifecycleHooks?: JournalLifecycleHook[];
  iniFile?: string;
  maxResults?: number;
  verbose?: boolean;
  perf?: PerfRecorder;
  perfEnabled?: boolean;
  gritsModule?: GritsModule;
  undoWorktreeRecorder?: UndoWorktreeRecorder;
}

export const DEFAULT_CL = "default";

/** The always-present, auto-created stream every repo starts on. */
export const DEFAULT_STREAM = "default";

/**
 * A changelist name is the user-facing identity of a pending CL. Auto-minted
 * CLs use the `<clonePrefix>.<seq>` shape, but agents may also choose
 * meaningful names like `step-1` or `fix-auth`. A valid name is a single
 * path-safe token: it starts with a letter or digit and contains only
 * letters, digits, `.`, `-`, or `_`. That keeps a CL name from ever being
 * confused with a file path, a shell glob, or a leading-dash flag.
 */
export function isValidClName(name: string): boolean {
  return /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name);
}

/**
 * A git commit is identified by bare hex with no separator: 40 chars for
 * SHA-1, 64 for SHA-256. A pending CL name must never take that shape or it
 * becomes indistinguishable from a submitted change in the pending-vs-submitted
 * namespace that `pack` and `apply` assume is disjoint. The match is
 * case-insensitive because git resolves uppercase hex too, so an uppercase or
 * mixed-case sha must be rejected just like a lowercase one.
 */
export function looksLikeCommitSha(name: string): boolean {
  return /^[0-9a-fA-F]{40}$/.test(name) || /^[0-9a-fA-F]{64}$/.test(name);
}

/**
 * A pending CL name is a valid CL token that is NOT commit-sha shaped. Every
 * site that mints or selects a pending CL from a raw string (`-c <cl>`,
 * `sd change <name>`, a `change -i` form) must gate on this so a sha-shaped
 * name can never collapse the pending and submitted namespaces.
 */
export function isValidPendingClName(name: string): boolean {
  return isValidClName(name) && !looksLikeCommitSha(name);
}
