import { revParse } from "../git/plumbing.js";

export interface RemoteTrackingBinding {
  remote?: string;
  remoteBranch?: string;
  lastPushedTip?: string;
  pr?: { lastSeenRemoteTip?: string };
}

// Soda keeps the target repo plain and does not configure a git upstream on the
// default branch, so ahead and behind must be measured against the remote tip soda
// itself caches in the stream binding, never against git @{upstream}. Resolution
// stays local with no fetch. Prefer the live remote-tracking ref, then the PR last
// seen remote tip, then the last pushed tip.
export function resolveBindingRemoteTip(
  repoRoot: string,
  binding: RemoteTrackingBinding | undefined,
): string | null {
  if (!binding?.remoteBranch) {
    return null;
  }
  const remote = binding.remote ?? "origin";
  const tracked = revParse(`refs/remotes/${remote}/${binding.remoteBranch}`, repoRoot);
  if (tracked) {
    return tracked;
  }
  return binding.pr?.lastSeenRemoteTip ?? binding.lastPushedTip ?? null;
}
