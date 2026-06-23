export type OpenAction = "edit" | "add" | "delete" | "branch" | "integrate";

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
   * explicit move ("sd edit -c 123 file" or "sd reopen -c 123 file").
   */
  auto?: boolean;
}

export interface PendingChangelist {
  description: string;
  files: OpenedFile[];
  createdAt: string;
  updatedAt: string;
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
}

/**
 * Versioned workspace store for carried conflicts. `version` gates forward
 * evolution: a store written by a newer soda is refused rather than misread.
 */
export interface ConflictState {
  version: 1;
  conflicts: CarryConflict[];
}

export interface PendingState {
  version: 1;
  changelists: Record<string, PendingChangelist>;
  /** Per-file chunk ownership overlay. Absent means every file is whole-file. */
  chunkOwnership?: ChunkOwnership;
}

export interface WorkspaceState {
  version: 1;
  lastKnownHEAD: string | null;
  lastReconcileAt: string | null;
}

/** A hidden, named line of work (Phase A: jj-style stream). */
export interface Stream {
  name: string;
  createdAt: string;
  /** Commit the stream tip points at; mirrors refs/sd/streams/<name>. */
  tip?: string;
  /** Remote the stream publishes to once bound (Phase C). Default "origin". */
  remote?: string;
  /** Remote branch this stream is bound to (Phase C); user-chosen, never auto. */
  remoteBranch?: string;
  /** Stream tip soda last published to remoteBranch; the CAS / lease anchor. */
  lastPushedTip?: string;
}

/**
 * The repo-wide stream registry plus the per-worktree current-stream pointer.
 * `current` maps a worktree name to its active stream; an absent entry means
 * the `default` stream. `defaultBranch` records the real git branch the
 * `default` stream re-attaches HEAD to (captured the first time a worktree
 * leaves the default stream).
 */
export interface StreamsState {
  version: 2;
  streams: Record<string, Stream>;
  current: Record<string, string>;
  defaultBranch?: string;
}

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

export interface SdGlobalOpts {
  client?: string;
  user?: string;
  port?: string;
  password?: string;
  workingDir?: string;
  iniFile?: string;
  maxResults?: number;
  verbose?: boolean;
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
