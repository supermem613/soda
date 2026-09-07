import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { requireGitBackend, runGitRaw } from "../platform/proc.js";
import { resolveGitDir } from "./head.js";

// Per-process, per-repo snapshot of local git config. soda reads
// remote.origin.url and core.hooksPath once each during bootstrap. Prefer the
// on-disk `.git/config` (no spawn). Fall back to `git config --list --local -z`
// when the file is missing or unreadable (MemoryPal, exotic layouts). git treats
// config keys case-insensitively and lowercases the variable name in --list
// output, so every key is normalized to lowercase for storage and lookup here.
const snapshots = new Map<string, Map<string, string>>();

/**
 * Parse a git-config INI body into last-wins key ‒ value. Handles section and
 * subsection headers, `#`/`;` comments, and simple `key = value` lines. Does not
 * expand `include.*` — callers that need include semantics keep the git spawn
 * fallback.
 */
export function parseGitConfigIni(text: string): Map<string, string> {
  const snap = new Map<string, string>();
  let section = "";
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (line.length === 0 || line.startsWith("#") || line.startsWith(";")) {
      continue;
    }
    if (line.startsWith("[") && line.endsWith("]")) {
      const inner = line.slice(1, -1).trim();
      const q = inner.indexOf('"');
      if (q === -1) {
        section = inner.toLowerCase();
      } else {
        const base = inner.slice(0, q).trim().toLowerCase();
        const end = inner.lastIndexOf('"');
        const sub = end > q ? inner.slice(q + 1, end) : "";
        section = `${base}.${sub.toLowerCase()}`;
      }
      continue;
    }
    if (!section) {
      continue;
    }
    const eq = line.indexOf("=");
    if (eq === -1) {
      continue;
    }
    const key = line.slice(0, eq).trim().toLowerCase();
    let value = line.slice(eq + 1).trim();
    if (
      (value.startsWith('"') && value.endsWith('"')) ||
      (value.startsWith("'") && value.endsWith("'"))
    ) {
      value = value.slice(1, -1);
    }
    snap.set(`${section}.${key}`, value);
  }
  return snap;
}

function localConfigFilePath(repoRoot: string): string | null {
  try {
    const gitDir = resolveGitDir(repoRoot);
    const commonDirFile = path.join(gitDir, "commondir");
    if (fs.existsSync(commonDirFile)) {
      const commonDir = fs.readFileSync(commonDirFile, "utf8").trim();
      const commonGitDir = path.isAbsolute(commonDir) ? commonDir : path.resolve(gitDir, commonDir);
      return path.join(commonGitDir, "config");
    }
    return path.join(gitDir, "config");
  } catch {
    return null;
  }
}

function loadLocalFromFs(repoRoot: string): Map<string, string> | null {
  const configPath = localConfigFilePath(repoRoot);
  if (!configPath || !fs.existsSync(configPath)) {
    return null;
  }
  try {
    return parseGitConfigIni(fs.readFileSync(configPath, "utf8"));
  } catch {
    return null;
  }
}

function loadLocalFromGit(repoRoot: string): Map<string, string> {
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
  return snap;
}

function loadSnapshot(repoRoot: string): Map<string, string> {
  const existing = snapshots.get(repoRoot);
  if (existing) {
    return existing;
  }
  // MemoryPal owns config in-process; host `.git/config` is empty/stale and
  // would hide remote.origin.url so pull/sync short-circuit to up-to-date.
  const fromFs =
    requireGitBackend().hasRepo?.(repoRoot) === true ? null : loadLocalFromFs(repoRoot);
  const snap = fromFs ?? loadLocalFromGit(repoRoot);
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

export function readEffectiveGitConfig(
  repoRoot: string,
): { ok: true; values: Map<string, string> } | { ok: false; error: string } {
  const result = runGitRaw(["config", "--list", "--includes", "-z"], { cwd: repoRoot });
  if (result.status !== 0) {
    return { ok: false, error: result.stderr.trim() || "git config failed" };
  }
  const values = new Map<string, string>();
  for (const entry of result.stdout.toString("utf8").split("\0")) {
    if (!entry) {
      continue;
    }
    const newline = entry.indexOf("\n");
    const key = (newline === -1 ? entry : entry.slice(0, newline)).toLowerCase();
    const value = newline === -1 ? "" : entry.slice(newline + 1);
    values.set(key, value);
  }
  return { ok: true, values };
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

function splitSimpleConfigKey(key: string): { section: string; name: string } | null {
  const lower = key.toLowerCase();
  const dot = lower.indexOf(".");
  if (dot <= 0 || lower.indexOf(".", dot + 1) !== -1) {
    // Only section.name (no subsection). Subsections need git's quoting rules.
    return null;
  }
  return { section: lower.slice(0, dot), name: lower.slice(dot + 1) };
}

function rewriteSimpleLocalConfig(
  text: string,
  section: string,
  name: string,
  mode: { kind: "set"; value: string } | { kind: "unset" },
): string {
  const lines = text.split(/\r?\n/);
  const out: string[] = [];
  let inSection = false;
  let sectionHadKey = false;
  let wrote = false;
  const header = `[${section}]`;

  const flushPendingInsert = (): void => {
    if (mode.kind === "set" && inSection && !sectionHadKey) {
      out.push(`\t${name} = ${mode.value}`);
      wrote = true;
      sectionHadKey = true;
    }
  };

  for (const line of lines) {
    const trimmed = line.trim();
    if (trimmed.startsWith("[") && trimmed.endsWith("]")) {
      flushPendingInsert();
      inSection = trimmed.toLowerCase() === header;
      sectionHadKey = false;
      out.push(line);
      continue;
    }
    if (inSection) {
      const eq = trimmed.indexOf("=");
      if (eq !== -1 && !trimmed.startsWith("#") && !trimmed.startsWith(";")) {
        const keyPart = trimmed.slice(0, eq).trim().toLowerCase();
        if (keyPart === name) {
          sectionHadKey = true;
          if (mode.kind === "set") {
            const indent = /^\s*/.exec(line)?.[0] ?? "\t";
            out.push(`${indent}${name} = ${mode.value}`);
            wrote = true;
          }
          // unset drops the line
          continue;
        }
      }
    }
    out.push(line);
  }
  flushPendingInsert();
  if (mode.kind === "set" && !wrote) {
    if (out.length > 0 && out[out.length - 1] !== "") {
      out.push("");
    }
    out.push(header);
    out.push(`\t${name} = ${mode.value}`);
  }
  let result = out.join("\n");
  if ((text.endsWith("\n") || text.endsWith("\r\n")) && !result.endsWith("\n")) {
    result += "\n";
  }
  return result;
}

function noteBootstrapLocalWrite(repoRoot: string, key: string, value: string, configPath: string): void {
  const boot = bootstrapSnapshots.get(repoRoot);
  if (boot) {
    boot.set(key.toLowerCase(), { value, origin: `file:${configPath}` });
  }
}

function noteBootstrapLocalUnset(repoRoot: string, key: string): void {
  const boot = bootstrapSnapshots.get(repoRoot);
  if (boot) {
    boot.delete(key.toLowerCase());
  }
}

/**
 * Write one simple local config key by editing `.git/config` (no git spawn).
 * Supports only `section.name` keys (no subsection). Returns false when the
 * backend owns config (MemoryPal), the file is missing, or the key shape needs
 * git. Measured: installGitInterlock paid 1 `config core.hooksPath` spawn per
 * RealSdRepo adopt (~17 contract-lane hits at lane 201).
 */
export function writeLocalConfigValue(repoRoot: string, key: string, value: string): boolean {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return false;
  }
  const parts = splitSimpleConfigKey(key);
  if (!parts) {
    return false;
  }
  const configPath = localConfigFilePath(repoRoot);
  if (!configPath || !fs.existsSync(configPath)) {
    return false;
  }
  try {
    const before = fs.readFileSync(configPath, "utf8");
    const after = rewriteSimpleLocalConfig(before, parts.section, parts.name, { kind: "set", value });
    if (after !== before) {
      fs.writeFileSync(configPath, after);
    }
    noteLocalConfigWrite(repoRoot, key, value);
    noteBootstrapLocalWrite(repoRoot, key, value, configPath);
    return true;
  } catch {
    return false;
  }
}

/**
 * Unset one simple local config key by editing `.git/config`. Same limits as
 * writeLocalConfigValue. Returns true when the file path was handled (including
 * key already absent).
 */
export function unsetLocalConfigValue(repoRoot: string, key: string): boolean {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return false;
  }
  const parts = splitSimpleConfigKey(key);
  if (!parts) {
    return false;
  }
  const configPath = localConfigFilePath(repoRoot);
  if (!configPath || !fs.existsSync(configPath)) {
    return false;
  }
  try {
    const before = fs.readFileSync(configPath, "utf8");
    const after = rewriteSimpleLocalConfig(before, parts.section, parts.name, { kind: "unset" });
    if (after !== before) {
      fs.writeFileSync(configPath, after);
    }
    noteLocalConfigUnset(repoRoot, key);
    noteBootstrapLocalUnset(repoRoot, key);
    return true;
  } catch {
    return false;
  }
}

// Per-process, per-repo snapshot of CROSS-SCOPE git config (system, global, and
// local) with origins. soda bootstraps several keys per invocation via
// `git config --show-origin --get <key>`, one cold spawn each, including
// soda-internal keys that are never in git and always miss. Serving them from a
// single config --list --show-origin -z collapses those per-key spawns
// into one per process. In --list output scopes are system, then global,
// then local, so a last-wins map matches config --get precedence. Keys are
// lowercased to match --list normalization.
const bootstrapSnapshots = new Map<string, Map<string, { value: string; origin: string }>>();

function isNullConfigPath(p: string | undefined): boolean {
  if (p === undefined || p === "") {
    return false;
  }
  const norm = p.replace(/\\/g, "/").toLowerCase();
  return norm === "nul" || norm === "/dev/null" || norm === "null";
}

function fileIsEmptyOrMissing(p: string | undefined): boolean {
  if (p === undefined || p === "" || isNullConfigPath(p)) {
    return true;
  }
  try {
    if (!fs.existsSync(p)) {
      return true;
    }
    return fs.statSync(p).size === 0;
  } catch {
    return true;
  }
}

/**
 * True when the process env nullifies system and global gitconfig the same way
 * contract fixtures do (GIT_CONFIG_SYSTEM → NUL, GIT_CONFIG_GLOBAL → empty).
 * Production leaves both unset, so this stays false and we still spawn
 * show-origin. When true, local config alone matches `git config --get`.
 *
 * Measured: contracts pay ~12 show-origin list spawns per lane when higher
 * scopes are already empty under the fixture pin.
 */
function higherGitConfigScopesNullified(): boolean {
  const sys = process.env.GIT_CONFIG_SYSTEM;
  const glob = process.env.GIT_CONFIG_GLOBAL;
  // Both must be explicitly pinned. Unset means "use real system/global".
  if (sys === undefined || glob === undefined) {
    return false;
  }
  if (!isNullConfigPath(sys) && !fileIsEmptyOrMissing(sys)) {
    return false;
  }
  return fileIsEmptyOrMissing(glob);
}

function loadBootstrapFromLocalFs(repoRoot: string): Map<string, { value: string; origin: string }> | null {
  const configPath = localConfigFilePath(repoRoot);
  const local = loadLocalFromFs(repoRoot);
  if (!configPath || !local) {
    return null;
  }
  const snap = new Map<string, { value: string; origin: string }>();
  for (const [key, value] of local) {
    snap.set(key, { value, origin: `file:${configPath}` });
  }
  return snap;
}

function loadBootstrapSnapshot(repoRoot: string): Map<string, { value: string; origin: string }> {
  const existing = bootstrapSnapshots.get(repoRoot);
  if (existing) {
    return existing;
  }
  // Host-local FS only when higher scopes are null and the backend does not own
  // config (MemoryPal writes soda.client / user.* in-process, not on disk).
  if (higherGitConfigScopesNullified() && requireGitBackend().hasRepo?.(repoRoot) !== true) {
    const fromLocal = loadBootstrapFromLocalFs(repoRoot);
    if (fromLocal) {
      bootstrapSnapshots.set(repoRoot, fromLocal);
      return fromLocal;
    }
  }
  const snap = new Map<string, { value: string; origin: string }>();
  const r = runGitRaw(["config", "--list", "--show-origin", "-z"], { cwd: repoRoot });
  if (r.status === 0) {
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
