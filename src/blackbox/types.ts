export const BLACKBOX_SCHEMA_VERSION = 1 as const;

export type BlackboxRecord = BeginRecord | EndRecord;

export type RecoveryMeta = {
  repoRoot?: string;
  workspaceDir?: string;
  stream?: string;
  sidequest?: string;
  head?: string;
  ref?: string | null;
};

type UndoPayloadPlaceholder = {
  /**
   * Reserved for the future undo record payload. Storage preserves the field,
   * but this foundation layer must not interpret or create undo data.
   */
  undo?: unknown;
};

export type BeginRecord = UndoPayloadPlaceholder & {
  v: typeof BLACKBOX_SCHEMA_VERSION;
  type: "begin";
  eventId: string;
  ts: string;
  command: string;
  argv: string[];
  cwd: string;
  worktree: string | null;
  pid: number;
  sdVersion?: string;
  recovery?: RecoveryMeta;
};

export type EndRecord = UndoPayloadPlaceholder & {
  v: typeof BLACKBOX_SCHEMA_VERSION;
  type: "end";
  eventId: string;
  ts: string;
  status: "ok" | "error";
  exitCode: number | null;
  durationMs: number;
  errorMessage?: string;
  outputPreview?: string;
  recovery?: RecoveryMeta;
};
