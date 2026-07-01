import { JOURNAL_CAPTURE_EXEMPT, isJournalCaptureExempt } from "../journal/captureContract.js";

export { JOURNAL_CAPTURE_EXEMPT, isJournalCaptureExempt };

export const BLACKBOX_CAPTURE_EXEMPT = JOURNAL_CAPTURE_EXEMPT;
export const isBlackboxCaptureExempt = isJournalCaptureExempt;
