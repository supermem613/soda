import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ensureDir,
  repoWorkspaceDir,
  requireGitBackend,
  resolveGitDir,
  runGitRaw
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/git/configCache.ts
import path from "node:path";
var snapshots = /* @__PURE__ */ new Map();
function parseGitConfigIni(text) {
  const snap = /* @__PURE__ */ new Map();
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
    if (value.startsWith('"') && value.endsWith('"') || value.startsWith("'") && value.endsWith("'")) {
      value = value.slice(1, -1);
    }
    snap.set(`${section}.${key}`, value);
  }
  return snap;
}
function localConfigFilePath(repoRoot) {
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
function loadLocalFromFs(repoRoot) {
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
function loadLocalFromGit(repoRoot) {
  const snap = /* @__PURE__ */ new Map();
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
function loadSnapshot(repoRoot) {
  const existing = snapshots.get(repoRoot);
  if (existing) {
    return existing;
  }
  const fromFs = requireGitBackend().hasRepo?.(repoRoot) === true ? null : loadLocalFromFs(repoRoot);
  const snap = fromFs ?? loadLocalFromGit(repoRoot);
  snapshots.set(repoRoot, snap);
  return snap;
}
function localConfigValue(repoRoot, key) {
  const value = loadSnapshot(repoRoot).get(key.toLowerCase());
  if (value === void 0) {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}
function readEffectiveGitConfig(repoRoot) {
  const result = runGitRaw(["config", "--list", "--includes", "-z"], { cwd: repoRoot });
  if (result.status !== 0) {
    return { ok: false, error: result.stderr.trim() || "git config failed" };
  }
  const values = /* @__PURE__ */ new Map();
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
function noteLocalConfigWrite(repoRoot, key, value) {
  loadSnapshot(repoRoot).set(key.toLowerCase(), value);
}
function noteLocalConfigUnset(repoRoot, key) {
  const snap = snapshots.get(repoRoot);
  if (snap) {
    snap.delete(key.toLowerCase());
  }
}
function splitSimpleConfigKey(key) {
  const lower = key.toLowerCase();
  const dot = lower.indexOf(".");
  if (dot <= 0 || lower.indexOf(".", dot + 1) !== -1) {
    return null;
  }
  return { section: lower.slice(0, dot), name: lower.slice(dot + 1) };
}
function rewriteSimpleLocalConfig(text, section, name, mode) {
  const lines = text.split(/\r?\n/);
  const out = [];
  let inSection = false;
  let sectionHadKey = false;
  let wrote = false;
  const header = `[${section}]`;
  const flushPendingInsert = () => {
    if (mode.kind === "set" && inSection && !sectionHadKey) {
      out.push(`	${name} = ${mode.value}`);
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
            const indent = /^\s*/.exec(line)?.[0] ?? "	";
            out.push(`${indent}${name} = ${mode.value}`);
            wrote = true;
          }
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
    out.push(`	${name} = ${mode.value}`);
  }
  let result = out.join("\n");
  if ((text.endsWith("\n") || text.endsWith("\r\n")) && !result.endsWith("\n")) {
    result += "\n";
  }
  return result;
}
function noteBootstrapLocalWrite(repoRoot, key, value, configPath) {
  const boot = bootstrapSnapshots.get(repoRoot);
  if (boot) {
    boot.set(key.toLowerCase(), { value, origin: `file:${configPath}` });
  }
}
function noteBootstrapLocalUnset(repoRoot, key) {
  const boot = bootstrapSnapshots.get(repoRoot);
  if (boot) {
    boot.delete(key.toLowerCase());
  }
}
function writeLocalConfigValue(repoRoot, key, value) {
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
function unsetLocalConfigValue(repoRoot, key) {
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
var bootstrapSnapshots = /* @__PURE__ */ new Map();
function isNullConfigPath(p) {
  if (p === void 0 || p === "") {
    return false;
  }
  const norm = p.replace(/\\/g, "/").toLowerCase();
  return norm === "nul" || norm === "/dev/null" || norm === "null";
}
function fileIsEmptyOrMissing(p) {
  if (p === void 0 || p === "" || isNullConfigPath(p)) {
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
function higherGitConfigScopesNullified() {
  const sys = process.env.GIT_CONFIG_SYSTEM;
  const glob = process.env.GIT_CONFIG_GLOBAL;
  if (sys === void 0 || glob === void 0) {
    return false;
  }
  if (!isNullConfigPath(sys) && !fileIsEmptyOrMissing(sys)) {
    return false;
  }
  return fileIsEmptyOrMissing(glob);
}
function loadBootstrapFromLocalFs(repoRoot) {
  const configPath = localConfigFilePath(repoRoot);
  const local = loadLocalFromFs(repoRoot);
  if (!configPath || !local) {
    return null;
  }
  const snap = /* @__PURE__ */ new Map();
  for (const [key, value] of local) {
    snap.set(key, { value, origin: `file:${configPath}` });
  }
  return snap;
}
function loadBootstrapSnapshot(repoRoot) {
  const existing = bootstrapSnapshots.get(repoRoot);
  if (existing) {
    return existing;
  }
  if (higherGitConfigScopesNullified() && requireGitBackend().hasRepo?.(repoRoot) !== true) {
    const fromLocal = loadBootstrapFromLocalFs(repoRoot);
    if (fromLocal) {
      bootstrapSnapshots.set(repoRoot, fromLocal);
      return fromLocal;
    }
  }
  const snap = /* @__PURE__ */ new Map();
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
function bootstrapConfigEntry(repoRoot, key) {
  const hit = loadBootstrapSnapshot(repoRoot).get(key.toLowerCase());
  if (!hit) {
    return null;
  }
  return { value: hit.value, sourcePath: hit.origin.replace(/^file:/, "") };
}
function resetLocalConfigCache() {
  snapshots.clear();
  bootstrapSnapshots.clear();
}

// src/dev/perfToggle.ts
import path2 from "node:path";
function perfTogglePath(workspaceDir) {
  return path2.join(workspaceDir, "dev", "perf.json");
}
function readPerfToggle(repoRoot) {
  try {
    const markerPath = perfTogglePath(repoWorkspaceDir(repoRoot));
    if (!fs.existsSync(markerPath)) {
      return false;
    }
    const parsed = (
      /* SAFETY: asserted as { enabled?: boolean }. */
      JSON.parse(fs.readFileSync(markerPath, "utf8"))
    );
    return parsed.enabled === true;
  } catch {
    return false;
  }
}
function writePerfToggle(repoRoot, enabled) {
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const markerPath = perfTogglePath(workspaceDir);
  if (!enabled) {
    try {
      fs.rmSync(markerPath, { force: true });
    } catch {
    }
    return false;
  }
  ensureDir(path2.dirname(markerPath));
  fs.writeFileSync(markerPath, JSON.stringify({ version: 1, enabled: true }, null, 2), "utf8");
  return true;
}

export {
  parseGitConfigIni,
  localConfigValue,
  readEffectiveGitConfig,
  noteLocalConfigWrite,
  noteLocalConfigUnset,
  writeLocalConfigValue,
  unsetLocalConfigValue,
  bootstrapConfigEntry,
  resetLocalConfigCache,
  perfTogglePath,
  readPerfToggle,
  writePerfToggle
};
