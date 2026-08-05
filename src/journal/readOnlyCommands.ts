/**
 * Commands whose own body can never change workspace state, so they must not
 * pay for an undo snapshot pair that is written and then immediately deleted.
 *
 * Membership here is a correctness contract, not a naming convention. A command
 * belongs here only when BOTH hold, and misclassifying one silently removes
 * undo for a real mutation without failing loudly:
 *
 *  1. It runs through `runReadCommand` or `runTextReadCommand`, so `buildContext` never reconciles,
 *     never retires consumed opened entries, and never persists auto-discovery.
 *     A command that reads pending state must fold auto-discovery in through
 *     `previewAutoDiscoveredPending` with `persistExplicitRebase: false`, or
 *     that overlay will write the pending file it was asked only to preview.
 *  2. Its own body performs no workspace write for any argument or flag it
 *     accepts. A command that mutates under a flag such as `--fix` is
 *     classified per invocation elsewhere and does not belong here.
 *
 * `runReadCommand` still runs `refreshStaleCheckout`, which repairs a checkout
 * the workspace already recorded as stale. That repair is shared by every read
 * runner and is deliberately outside this contract.
 *
 * `test/unit/undo-redo-coverage.test.ts` cross-checks this list against the
 * `read-preserves-redo` category of the undo/redo coverage manifest.
 */
export const READ_ONLY_COMMANDS: readonly string[] = [
  "annotate",
  "chunks",
  "conflicts",
  "describe",
  "filelog",
  "files",
  "history",
  "labels",
  "materialize",
  "print",
  "tdiff",
];

export function isReadOnlyCommand(command: string): boolean {
  return READ_ONLY_COMMANDS.includes(command);
}
