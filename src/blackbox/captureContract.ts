/**
 * The single in-memory source of truth for blackbox capture exemptions.
 * Every command that does NOT record a begin/end through runCommand MUST be
 * listed here with a reason. A command that is neither captured nor listed here
 * is a bug: the blackbox-coverage tests and the e2e harness enforce this.
 */
export const BLACKBOX_CAPTURE_EXEMPT: ReadonlyMap<string, string> = new Map([
  ["status", "deliberately ultra-light shell-prompt snapshot; bypasses buildContext for latency"],
  ["update", "self-update (git pull + npm install + rebuild); not a workspace operation"],
  ["schema", "emits the static command catalog; does no repo work"],
  ["doctor", "read-only health check records nothing; only `doctor --fix` mutates and is captured at runtime"],
  ["help", "usage text handled by commander"],
  ["blackbox", "reads the recorder; must not record itself (avoids self-noise and recursion)"],
]);

export function isBlackboxCaptureExempt(command: string): boolean {
  return BLACKBOX_CAPTURE_EXEMPT.has(command);
}
