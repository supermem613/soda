import { runGitRaw } from "../platform/proc.js";

// Per-process, per-repo snapshot of local git config. soda reads
// remote.origin.url and core.hooksPath once each during bootstrap. Serving both
// from a single `git config --list --local -z` collapses two cold git spawns
// into one per invocation. git treats config keys case-insensitively and
// lowercases the variable name in --list output, so every key is normalized to
// lowercase for storage and lookup here.
const snapshots = new Map<string, Map<string, string>>();

function loadSnapshot(repoRoot: string): Map<string, string> {
  const existing = snapshots.get(repoRoot);
  if (existing) {
    return existing;
  }
  const snap = new Map<string, string>();
  const r = runGitRaw(["config", "--list", "--local", "-z"], { cwd: repoRoot });
  if (r.status === 0) {
    for (const entry of r.stdout.toString("utf8").split("\0")) {
      if (entry.length === 0) {
        continue;
      }
      const nl = entry.indexOf("\n");
      const key = (nl === -1 ? entry : entry.slice(0, nl)).toLowerCase();
      const value = nl === -1 ? "" : entry.slice(nl + 1);
      snap.set(key, value);
    }
  }
  snapshots.set(repoRoot, snap);
  return snap;
}

/** Read one local config value, loading the per-repo snapshot on first access. */
export function localConfigValue(repoRoot: string, key: string): string | null {
  const value = loadSnapshot(repoRoot).get(key.toLowerCase());
  if (value === undefined) {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

/** Record a local config value this process just wrote so reads stay correct. */
export function noteLocalConfigWrite(repoRoot: string, key: string, value: string): void {
  loadSnapshot(repoRoot).set(key.toLowerCase(), value);
}

/** Record that this process just unset a local config key. */
export function noteLocalConfigUnset(repoRoot: string, key: string): void {
  const snap = snapshots.get(repoRoot);
  if (snap) {
    snap.delete(key.toLowerCase());
  }
}

/** Clear the whole cache. Tests use this to simulate a fresh process. */
export function resetLocalConfigCache(): void {
  snapshots.clear();
}
