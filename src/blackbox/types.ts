import {
  JOURNAL_SCHEMA_VERSION,
  type JournalBeginRecord,
  type JournalEndRecord,
  type JournalRecoveryMeta,
  type JournalRecord,
  type JournalSentinelRecord,
  type JournalUndoRecordMeta,
} from "../journal/types.js";

export {
  JOURNAL_SCHEMA_VERSION,
  type JournalBeginRecord,
  type JournalEndRecord,
  type JournalRecoveryMeta,
  type JournalRecord,
  type JournalSentinelRecord,
  type JournalUndoRecordMeta,
};

export const BLACKBOX_SCHEMA_VERSION = JOURNAL_SCHEMA_VERSION;
export type BlackboxRecord = JournalRecord;
export type SentinelRecord = JournalSentinelRecord;
export type BeginRecord = JournalBeginRecord;
export type EndRecord = JournalEndRecord;
export type RecoveryMeta = JournalRecoveryMeta;
export type UndoRecordMeta = JournalUndoRecordMeta;
