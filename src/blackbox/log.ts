import {
  appendRecord as journalAppendRecord,
  readLatest as journalReadLatest,
  readRecords as journalReadRecords,
} from "../journal/log.js";

export type JournalLimits = import("../journal/log.js").JournalLimits;
export type Limits = JournalLimits;
export const appendRecord = journalAppendRecord;
export const readRecords = journalReadRecords;
export const readLatest = journalReadLatest;
