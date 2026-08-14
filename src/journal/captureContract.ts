/**
 * The single in-memory source of truth for journal capture exemptions.
 * Every command that does NOT record a begin/end through runCommand MUST be
 * listed here with a reason. A command that is neither captured nor listed here
 * is a bug: the journal-coverage tests and the e2e harness enforce this.
 */
export const JOURNAL_CAPTURE_EXEMPT: ReadonlyMap<string, string> = new Map([
  ["status", "deliberately ultra-light shell-prompt snapshot; bypasses buildContext for latency"],
  ["update", "self-update (git pull + npm install + rebuild); not a workspace operation"],
  ["schema", "emits the static command catalog; does no repo work"],
  ["doctor", "recovery health check and repair; fix mode must not snapshot broken state before removing it"],
  ["opened", "read-only pending-changelist view; reports auto-discovery as an overlay without writing workspace state"],
  ["diff", "read-only diff rendering; reports auto-discovery as an overlay without writing workspace state"],
  ["review", "read-only agent control plane over durable review sessions; never mutates workspace state"],
  ["help", "usage text handled by commander"],
  ["journal", "reads the recorder; must not record itself (avoids self-noise and recursion)"],
  ["uninit", "tears down the workspace and its journal; cannot record a begin/end into state it is deleting"],
  ["dev", "developer-only git interlock toggle that writes plain text directly and never touches workspace state"],
]);

export function isJournalCaptureExempt(command: string): boolean {
  return JOURNAL_CAPTURE_EXEMPT.has(command);
}
