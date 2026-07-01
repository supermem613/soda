export const BLACKBOX_SCHEMA_VERSION = 1 as const;

export type BlackboxRecord = BeginRecord | EndRecord | SentinelRecord;

export type SentinelRecord = {
  v: typeof BLACKBOX_SCHEMA_VERSION;
  type: "sentinel";
  ts: string;
  command: string;
  argv: string[];
  cwd: string;
  pid: number;
  eventId: string;
  reason: string;
};

export type RecoveryMeta = {
  repoRoot?: string;
  workspaceDir?: string;
  stream?: string;
  sidequest?: string;
  head?: string;
  ref?: string | null;
};

export type UndoRecordMeta = {
  eligible: boolean;
  reason?: string;
  snapshot?: string;
  stateHash?: string;
  eventId?: string;
  command?: string;
};

type UndoPayload = {
  undo?: UndoRecordMeta;
};

export type BeginRecord = UndoPayload & {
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

export type EndRecord = UndoPayload & {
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
