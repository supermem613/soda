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

// Per-process, per-repo snapshot of CROSS-SCOPE git config (system, global, and
// local) with origins. soda bootstraps several keys per invocation via
// `git config --show-origin --get <key>`, one cold spawn each, including
// soda-internal keys that are never in git and always miss. Serving them from a
// single `git config --list --show-origin -z` collapses those per-key spawns
// into one per process. In --list output git emits scopes system, then global,
// then local, so a last-wins map matches `git config --get` precedence. Keys are
// lowercased to match git's --list normalization.
const bootstrapSnapshots = new Map<string, Map<string, { value: string; origin: string }>>();

function loadBootstrapSnapshot(repoRoot: string): Map<string, { value: string; origin: string }> {
  const existing = bootstrapSnapshots.get(repoRoot);
  if (existing) {
    return existing;
  }
  const snap = new Map<string, { value: string; origin: string }>();
  const r = runGitRaw(["config", "--list", "--show-origin", "-z"], { cwd: repoRoot });
  if (r.status === 0) {
    // Real git with -z --show-origin emits, per variable, the origin as its own
    // NUL-terminated field followed by a `key\nvalue` NUL-terminated field:
    //   <origin>\0<key>\n<value>\0 ...
    // The in-memory test backend ignores --show-origin and emits only the
    // `key\nvalue` field. Both are handled: a NUL field with no newline is an
    // origin that applies to the next field, and a field with a newline is a
    // key/value whose origin is whatever origin field preceded it, if any.
    let pendingOrigin = "";
    for (const token of r.stdout.toString("utf8").split("\0")) {
      if (token.length === 0) {
        continue;
      }
      const nl = token.indexOf("\n");
      if (nl === -1) {
        pendingOrigin = token;
        continue;
      }
      const key = token.slice(0, nl).toLowerCase();
      const value = token.slice(nl + 1);
      snap.set(key, { value, origin: pendingOrigin });
      pendingOrigin = "";
    }
  }
  bootstrapSnapshots.set(repoRoot, snap);
  return snap;
}

/**
 * Read one git-bootstrapped config value across all scopes, loading the per-repo
 * cross-scope snapshot on first access. Returns the raw value and the origin
 * file path with git's `file:` prefix stripped, or null when the key is absent
 * from every scope. The caller applies its own empty-value policy.
 */
export function bootstrapConfigEntry(repoRoot: string, key: string): { value: string; sourcePath: string } | null {
  const hit = loadBootstrapSnapshot(repoRoot).get(key.toLowerCase());
  if (!hit) {
    return null;
  }
  return { value: hit.value, sourcePath: hit.origin.replace(/^file:/, "") };
}

/** Clear the whole cache. Tests use this to simulate a fresh process. */
export function resetLocalConfigCache(): void {
  snapshots.clear();
  bootstrapSnapshots.clear();
}
