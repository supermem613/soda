export const JOURNAL_SCHEMA_VERSION = 1 as const;

export type JournalRecord = JournalBeginRecord | JournalEndRecord | JournalSentinelRecord;

export type JournalSentinelRecord = {
  v: typeof JOURNAL_SCHEMA_VERSION;
  type: "sentinel";
  ts: string;
  command: string;
  argv: string[];
  cwd: string;
  pid: number;
  eventId: string;
  reason: string;
};

export type JournalRecoveryMeta = {
  repoRoot?: string;
  workspaceDir?: string;
  stream?: string;
  sidequest?: string;
  head?: string;
  ref?: string | null;
};

export type JournalUndoRecordMeta = {
  eligible: boolean;
  reason?: string;
  snapshot?: string;
  stateHash?: string;
  eventId?: string;
  command?: string;
};

export type JournalErrorMeta = {
  name: string;
  code?: string;
  stack?: string;
};

type JournalUndoPayload = {
  undo?: JournalUndoRecordMeta;
};

export type JournalBeginRecord = JournalUndoPayload & {
  v: typeof JOURNAL_SCHEMA_VERSION;
  type: "begin";
  eventId: string;
  ts: string;
  command: string;
  argv: string[];
  cwd: string;
  worktree: string | null;
  pid: number;
  sdVersion?: string;
  recovery?: JournalRecoveryMeta;
};

export type JournalEndRecord = JournalUndoPayload & {
  v: typeof JOURNAL_SCHEMA_VERSION;
  type: "end";
  eventId: string;
  ts: string;
  status: "ok" | "error";
  exitCode: number | null;
  durationMs: number;
  errorMessage?: string;
  error?: JournalErrorMeta;
  outputPreview?: string;
  recovery?: JournalRecoveryMeta;
  /**
   * Repo lifecycle hooks sd ran at this command's verb boundary. Recorded as a
   * dedicated field rather than left to outputPreview, which is capped and
   * therefore cannot be relied on as forensics for what actually ran.
   */
  lifecycleHooks?: JournalLifecycleHook[];
};

export interface JournalLifecycleHook {
  hook: string;
  ran: boolean;
  exitCode: number;
  durationMs: number;
  skipped?: string;
}
