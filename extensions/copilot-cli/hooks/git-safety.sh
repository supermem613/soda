#!/usr/bin/env bash
# Copilot CLI hook: hard-deny agent-issued git writes in sd-managed repos.
#
# Full Unix/bash twin of git-safety.ps1 serving both hook events:
#   preToolUse     shell tools (bash/shell/powershell/run/execute) carrying a
#                  command string, including batched input.toolCalls payloads.
#   preMcpToolCall MCP tools carrying { tool:"git", args, cwd }.
#
# Enforcement scope is only sd-managed repos, detected purely from the
# filesystem with zero git or sd spawns. The sole bypass is the soda developer
# marker written by `sd dev git-interlock disable`.
#
# Uses node (present on Copilot CLI hosts) for strict JSON parsing and pure-fs
# checks, with a python3 fallback when node is unavailable.

set -euo pipefail

if command -v node >/dev/null 2>&1; then
  exec node -e '
const fs = require("node:fs");
const path = require("node:path");

const READ_ONLY = new Set([
  "status", "log", "diff", "show", "blame", "grep", "describe", "rev-parse", "rev-list",
  "for-each-ref", "cat-file", "ls-files", "ls-tree", "ls-remote", "shortlog", "whatchanged",
  "help", "version", "var", "check-ignore", "check-attr", "merge-base", "name-rev",
  "symbolic-ref", "annotate", "count-objects", "fsck", "verify-pack", "verify-commit", "verify-tag",
]);

const ALWAYS_MUTATES = new Set([
  "add", "am", "apply", "cherry-pick", "clean", "clone", "commit", "fetch", "filter-branch",
  "filter-repo", "gc", "init", "merge", "mv", "pull", "push", "rebase", "repack", "reset",
  "restore", "revert", "rm", "switch", "update-ref", "prune", "update-index",
]);

const SD_REPLACEMENT = {
  commit: "sd submit",
  add: "sd assign",
  push: "sd push",
  pull: "sd pull",
  fetch: "sd sync",
  reset: "sd rewind",
  switch: "sd change",
  checkout: "sd change",
  stash: "sd shelf",
  merge: "sd merge",
  revert: "sd revert",
};

// Parity with git-safety.ps1: 256 reachable-cwd candidates caps 2^8 guarded cd branches
// before failing closed so adversarial chains stay O(1) while normal multi-hop scripts pass.
const MAX_CWD_CANDIDATES = 256;

function writeDefer() {
  process.stdout.write("{}\n");
  process.exit(0);
}

function writeDeny(reason) {
  process.stdout.write(JSON.stringify({
    permissionDecision: "deny",
    permissionDecisionReason: reason,
    hookSpecificOutput: {
      hookEventName: "PreToolUse",
      permissionDecision: "deny",
      permissionDecisionReason: reason,
    },
  }) + "\n");
  process.exit(0);
}

const SAFE_CONFIG_KEY = /^(color(\.[a-z0-9-]+)*|core\.(quotepath|abbrev)|log\.[a-z0-9-]+|diff\.(renames|algorithm|mnemonicprefix|noprefix|colormoved|colormovedws|wserrorhighlight)|status\.[a-z0-9-]+|advice\.[a-z0-9-]+)$/;

function isSafeReadConfigOverride(spec) {
  if (!spec) return false;
  const s = String(spec);
  const eq = s.indexOf("=");
  const key = (eq >= 0 ? s.slice(0, eq) : s).toLowerCase();
  return SAFE_CONFIG_KEY.test(key);
}

function isReadOnlyConfigArgs(subArgs) {
  if (subArgs.length === 0) return true;
  const safeValueFlags = /^(-f|--file|--blob|--type|--default)$/;
  const safeQueryFlags = /^(--get|--get-all|--get-regexp|--get-urlmatch|--get-color|--get-colorbool)$/;
  const safeListFlags = /^(--list|-l)$/;
  const safeModFlags = /^(--global|--system|--local|--worktree|--file=.+|--blob=.+|--type=.+|--default=.+|--bool|--int|--bool-or-int|--path|--expiry-date|--null|-z|--name-only|--show-origin|--show-scope|--includes|--no-includes|--fixed-value)$/;
  let hasQuery = false;
  let hasList = false;
  let positional = 0;
  for (let i = 0; i < subArgs.length; i += 1) {
    const a = String(subArgs[i]);
    if (a === "--") {
      positional += subArgs.length - i - 1;
      break;
    }
    if (safeValueFlags.test(a)) {
      if (i + 1 >= subArgs.length) return false;
      i += 1;
      continue;
    }
    if (safeQueryFlags.test(a)) { hasQuery = true; continue; }
    if (safeListFlags.test(a)) { hasList = true; continue; }
    if (safeModFlags.test(a)) { continue; }
    if (a.startsWith("-")) return false;
    positional += 1;
  }
  if (hasList) return positional === 0 && !hasQuery;
  if (hasQuery) return positional >= 1 && positional <= 2;
  return positional <= 1;
}

function testMutatingSubcmd(sub, subArgs) {
  if (ALWAYS_MUTATES.has(sub)) return true;
  if (READ_ONLY.has(sub)) return false;
  switch (sub) {
    case "branch":
      if (subArgs.length === 0) return false;
      for (const a of subArgs) {
        if (!/^(-l|--list|-v|-vv|-a|--all|-r|--remotes|--show-current|--contains|--no-contains|--merged|--no-merged|--column|--sort=.*|--format=.*)$/.test(a)) {
          return true;
        }
      }
      return false;
    case "tag":
      if (subArgs.length === 0) return false;
      for (const a of subArgs) {
        if (!/^(-l|--list|-n\d*|--contains|--no-contains|--points-at|--merged|--no-merged|--column|--sort=.*|--format=.*)$/.test(a)) {
          return true;
        }
      }
      return false;
    case "checkout":
      return subArgs.length > 0;
    case "stash":
      if (subArgs.length === 0) return true;
      return !["list", "show"].includes(String(subArgs[0]).toLowerCase());
    case "config":
      return !isReadOnlyConfigArgs(subArgs);
    case "remote":
      if (subArgs.length === 0) return false;
      return !["-v", "--verbose", "show", "get-url"].includes(String(subArgs[0]).toLowerCase());
    case "notes":
      if (subArgs.length === 0) return false;
      return !["list", "show", "get-ref"].includes(String(subArgs[0]).toLowerCase());
    case "submodule":
      if (subArgs.length === 0) return false;
      return !["status", "summary"].includes(String(subArgs[0]).toLowerCase());
    case "worktree":
      if (subArgs.length === 0) return false;
      return String(subArgs[0]).toLowerCase() !== "list";
    case "replace":
      if (subArgs.length === 0) return false;
      for (const a of subArgs) {
        if (!/^(-l|--list|--format=.*)$/.test(a)) return true;
      }
      return false;
    case "reflog":
      if (subArgs.length === 0) return false;
      return ["expire", "delete"].includes(String(subArgs[0]).toLowerCase());
    case "bisect":
      if (subArgs.length === 0) return false;
      return !["log", "view", "visualize"].includes(String(subArgs[0]).toLowerCase());
    default:
      return true;
  }
}

function getMutatingFromArgv(argv) {
  if (!Array.isArray(argv) || argv.length === 0) return null;
  let j = 0;
  while (j < argv.length) {
    const t = String(argv[j]);
    if (t === "-C") { j += 2; continue; }
    if (t === "-c") {
      if (j + 1 >= argv.length || !isSafeReadConfigOverride(argv[j + 1])) return "-c";
      j += 2; continue;
    }
    if (t.length > 2 && t.startsWith("-c")) {
      if (!isSafeReadConfigOverride(t.slice(2))) return "-c";
      j += 1; continue;
    }
    if (t === "--config-env") {
      if (j + 1 >= argv.length || !isSafeReadConfigOverride(argv[j + 1])) return "--config-env";
      j += 2; continue;
    }
    if (t.startsWith("--config-env=")) {
      if (!isSafeReadConfigOverride(t.slice(13))) return "--config-env";
      j += 1; continue;
    }
    if (
      t.startsWith("--git-dir") || t.startsWith("--work-tree") ||
      t.startsWith("--namespace") || t === "--no-pager" ||
      t === "--bare" || t === "--paginate" || t === "-p"
    ) { j += 1; continue; }
    if (t.startsWith("-")) { j += 1; continue; }
    break;
  }
  if (j >= argv.length) return null;
  const sub = String(argv[j]).toLowerCase();
  const rest = argv.slice(j + 1).map(String);
  return testMutatingSubcmd(sub, rest) ? sub : null;
}

function getShellTokens(seg) {
  const tokens = [];
  let buf = "";
  let quote = null;
  for (let i = 0; i < seg.length; i += 1) {
    const ch = seg[i];
    if (quote) {
      if (ch === quote) quote = null;
      else buf += ch;
    } else if (ch === "\x27" || ch === "\"") {
      quote = ch;
    } else if (/\s/.test(ch)) {
      if (buf) { tokens.push(buf); buf = ""; }
    } else {
      buf += ch;
    }
  }
  if (buf) tokens.push(buf);
  return tokens;
}

function isRootedPath(p) {
  return path.isAbsolute(p) || /^[A-Za-z]:[\\/]/.test(p);
}

function resolveCdTarget(dir, current) {
  const trimmed = String(dir || "").trim();
  if (!trimmed || trimmed === "~") return current;
  return isRootedPath(trimmed) ? path.resolve(trimmed) : path.resolve(current, trimmed);
}

function normalizeCandidateKey(p) {
  return process.platform === "win32" ? p.toLowerCase() : p;
}

function getMutatingGitSubcommand(cmd, base) {
  if (!cmd || !/\bgit(\.exe)?\b/i.test(cmd)) return null;
  const candidates = new Map();
  candidates.set(normalizeCandidateKey(base), base);
  let saturated = false;
  const segments = cmd.split(/(?:\r?\n|\|\|?|&&?|;|`|\$\(|\))/);
  const cdNames = new Set(["cd", "chdir", "sl", "set-location", "pushd", "push-location"]);
  for (const rawSeg of segments) {
    const seg = rawSeg.trim();
    if (!seg) continue;
    const tokens = getShellTokens(seg);
    if (tokens.length === 0) continue;
    let i = 0;
    while (i < tokens.length) {
      const t = tokens[i];
      if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(t)) { i += 1; continue; }
      if (t === "sudo" || t === "env") { i += 1; continue; }
      break;
    }
    if (i >= tokens.length) continue;
    const cmdName = tokens[i].split(/[\\/]/).pop().toLowerCase();
    if (cdNames.has(cmdName)) {
      let j = i + 1;
      let target = null;
      while (j < tokens.length) {
        const tok = tokens[j];
        if (tok === "/d" || tok === "--" || tok === "-Path" || tok === "-LiteralPath") {
          j += 1;
          continue;
        }
        target = tok;
        break;
      }
      if (target) {
        const existing = Array.from(candidates.values());
        for (const c of existing) {
          if (candidates.size >= MAX_CWD_CANDIDATES) {
            saturated = true;
            break;
          }
          const resolved = resolveCdTarget(target, c);
          candidates.set(normalizeCandidateKey(resolved), resolved);
        }
      }
      continue;
    }
    if (cmdName !== "git" && cmdName !== "git.exe") continue;
    const rest = tokens.slice(i + 1);
    const sub = getMutatingFromArgv(rest);
    if (sub) {
      return { sub, argv: rest, cwds: Array.from(candidates.values()), saturated };
    }
  }
  return null;
}

function findRepoRoot(start) {
  if (!start) return null;
  let dir;
  try { dir = path.resolve(start); } catch { return null; }
  while (true) {
    if (fs.existsSync(path.join(dir, ".git"))) return dir;
    const parent = path.dirname(dir);
    if (!parent || parent === dir) return null;
    dir = parent;
  }
}

function getWorkspaceDir(repoRoot) {
  const dotGit = path.join(repoRoot, ".git");
  let stat;
  try { stat = fs.statSync(dotGit); } catch { return null; }
  let commonGitDir = null;
  if (stat.isDirectory()) {
    commonGitDir = dotGit;
  } else if (stat.isFile()) {
    let text;
    try { text = fs.readFileSync(dotGit, "utf8"); } catch { return null; }
    const line = text.split(/\r?\n/).find((l) => l.startsWith("gitdir: "));
    if (!line) return null;
    const gd = line.slice("gitdir: ".length).trim();
    const wtGitDir = isRootedPath(gd) ? path.resolve(gd) : path.resolve(repoRoot, gd);
    const commondirPath = path.join(wtGitDir, "commondir");
    if (fs.existsSync(commondirPath)) {
      const rel = fs.readFileSync(commondirPath, "utf8").trim();
      commonGitDir = isRootedPath(rel) ? path.resolve(rel) : path.resolve(wtGitDir, rel);
    } else {
      commonGitDir = path.resolve(wtGitDir, "..", "..");
    }
  } else {
    return null;
  }
  return path.join(path.dirname(commonGitDir), ".sd");
}

function resolveEffectiveCwd(argv, base) {
  let eff = base;
  if (!Array.isArray(argv)) return eff;
  let k = 0;
  while (k < argv.length) {
    const t = String(argv[k]);
    if (t === "-C" && k + 1 < argv.length) {
      const v = String(argv[k + 1]);
      eff = isRootedPath(v) ? path.resolve(v) : path.resolve(eff, v);
      k += 2;
      continue;
    }
    if (t === "-c" && k + 1 < argv.length) { k += 2; continue; }
    if (t.startsWith("-")) { k += 1; continue; }
    break;
  }
  return eff;
}

function convertFromMaybeJson(raw) {
  if (raw == null) return null;
  if (typeof raw === "string") {
    try { return JSON.parse(raw); } catch { return raw; }
  }
  return raw;
}

function testSdManagedWrite(effCwd) {
  if (!effCwd) return false;
  const repoRoot = findRepoRoot(effCwd);
  if (!repoRoot) return false;
  const ws = getWorkspaceDir(repoRoot);
  if (!ws) return false;
  if (!fs.existsSync(path.join(ws, "meta.json"))) return false;
  let repoId = "";
  try { repoId = fs.readFileSync(path.join(ws, "repo-id"), "utf8").trim(); } catch { repoId = ""; }
  if (!repoId) return false;
  const sdHooksDir = path.join(ws, "git-hooks");
  if (
    fs.existsSync(path.join(sdHooksDir, ".developer-disabled")) ||
    fs.existsSync(path.join(sdHooksDir, ".disabled"))
  ) {
    return false;
  }
  return true;
}

function getCallDenyReason(argsRaw, baseCwd) {
  const argObj = convertFromMaybeJson(argsRaw);
  let mutatingSub = null;
  let cwdCandidates = [];
  let forceDeny = false;

  if (argObj && typeof argObj === "object" && !Array.isArray(argObj) && argObj.tool != null) {
    const innerBase = String(argObj.tool).split(/[\\/]/).pop().toLowerCase();
    if (innerBase !== "git" && innerBase !== "git.exe") return null;
    const argv = Array.isArray(argObj.args)
      ? argObj.args.map(String)
      : argObj.args != null
        ? [String(argObj.args)]
        : [];
    const cwd = argObj.cwd ? String(argObj.cwd) : baseCwd;
    mutatingSub = getMutatingFromArgv(argv);
    cwdCandidates = [resolveEffectiveCwd(argv, cwd)];
  } else {
    let command = "";
    if (typeof argObj === "string") command = argObj;
    else if (argObj && typeof argObj === "object") {
      if (argObj.command) command = String(argObj.command);
      else if (argObj.cmd) command = String(argObj.cmd);
      else if (argObj.script) command = String(argObj.script);
    }
    if (!command) return null;
    const shellMatch = getMutatingGitSubcommand(command, baseCwd);
    if (shellMatch) {
      mutatingSub = shellMatch.sub;
      cwdCandidates = shellMatch.cwds.map((c) => resolveEffectiveCwd(shellMatch.argv, c));
      if (shellMatch.saturated) forceDeny = true;
    }
  }

  if (!mutatingSub) return null;
  let hit = forceDeny;
  for (const c of cwdCandidates) {
    if (testSdManagedWrite(c)) { hit = true; break; }
  }
  if (!hit) return null;

  const replacement = SD_REPLACEMENT[mutatingSub];
  if (replacement) {
    return `Raw \x27git ${mutatingSub}\x27 is blocked in this sd-managed repo. Use \x27${replacement}\x27 instead, or run \x27sd dev git-interlock disable -d <why>\x27 to bypass.`;
  }
  return `Raw \x27git ${mutatingSub}\x27 mutates this sd-managed repo and is blocked. Use the equivalent \x27sd\x27 command, or run \x27sd dev git-interlock disable -d <why>\x27 to bypass.`;
}

let data;
try {
  const raw = fs.readFileSync(0, "utf8");
  data = JSON.parse(raw);
} catch {
  writeDefer();
}
if (data && typeof data === "object" && data.input != null) {
  data = data.input;
}
if (!data || typeof data !== "object") {
  writeDefer();
}

const baseCwd = data.cwd ? String(data.cwd)
  : data.workingDirectory ? String(data.workingDirectory)
  : process.cwd();

if (Array.isArray(data.toolCalls) && data.toolCalls.length >= 1) {
  const denies = {};
  for (const call of data.toolCalls) {
    if (!call || !call.id) continue;
    const reason = getCallDenyReason(call.args, baseCwd);
    if (reason) denies[String(call.id)] = reason;
  }
  process.stdout.write(JSON.stringify(denies) + "\n");
  process.exit(0);
}

const argsRaw = data.toolArgs != null ? data.toolArgs
  : data.arguments != null ? data.arguments
  : data.tool_input != null ? data.tool_input
  : data.command != null ? String(data.command)
  : null;

const reason = getCallDenyReason(argsRaw, baseCwd);
if (reason) writeDeny(reason);
writeDefer();
'
fi

if command -v python3 >/dev/null 2>&1; then
  exec python3 -c '
import json, os, re, sys

READ_ONLY = {
    "status","log","diff","show","blame","grep","describe","rev-parse","rev-list",
    "for-each-ref","cat-file","ls-files","ls-tree","ls-remote","shortlog","whatchanged",
    "help","version","var","check-ignore","check-attr","merge-base","name-rev",
    "symbolic-ref","annotate","count-objects","fsck","verify-pack","verify-commit","verify-tag",
}
ALWAYS_MUTATES = {
    "add","am","apply","cherry-pick","clean","clone","commit","fetch","filter-branch",
    "filter-repo","gc","init","merge","mv","pull","push","rebase","repack","reset",
    "restore","revert","rm","switch","update-ref","prune","update-index",
}
SD_REPLACEMENT = {
    "commit":"sd submit","add":"sd assign","push":"sd push","pull":"sd pull",
    "fetch":"sd sync","reset":"sd rewind","switch":"sd change","checkout":"sd change",
    "stash":"sd shelf","merge":"sd merge","revert":"sd revert",
}
MAX_CWD_CANDIDATES = 256

def write_defer():
    sys.stdout.write("{}\n")
    sys.exit(0)

def write_deny(reason):
    sys.stdout.write(json.dumps({
        "permissionDecision": "deny",
        "permissionDecisionReason": reason,
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        },
    }) + "\n")
    sys.exit(0)

SAFE_CONFIG_KEY = re.compile(r"^(color(\.[a-z0-9-]+)*|core\.(quotepath|abbrev)|log\.[a-z0-9-]+|diff\.(renames|algorithm|mnemonicprefix|noprefix|colormoved|colormovedws|wserrorhighlight)|status\.[a-z0-9-]+|advice\.[a-z0-9-]+)$")

def is_safe_read_config_override(spec):
    if not spec: return False
    s = str(spec)
    key = (s.split("=", 1)[0]).lower()
    return bool(SAFE_CONFIG_KEY.match(key))

def is_read_only_config_args(sub_args):
    if not sub_args: return True
    safe_value_flags = re.compile(r"^(-f|--file|--blob|--type|--default)$")
    safe_query_flags = re.compile(r"^(--get|--get-all|--get-regexp|--get-urlmatch|--get-color|--get-colorbool)$")
    safe_list_flags = re.compile(r"^(--list|-l)$")
    safe_mod_flags = re.compile(r"^(--global|--system|--local|--worktree|--file=.+|--blob=.+|--type=.+|--default=.+|--bool|--int|--bool-or-int|--path|--expiry-date|--null|-z|--name-only|--show-origin|--show-scope|--includes|--no-includes|--fixed-value)$")
    has_query = False
    has_list = False
    positional = 0
    i = 0
    while i < len(sub_args):
        a = str(sub_args[i])
        if a == "--":
            positional += len(sub_args) - i - 1
            break
        if safe_value_flags.match(a):
            if i + 1 >= len(sub_args): return False
            i += 2; continue
        if safe_query_flags.match(a): has_query = True; i += 1; continue
        if safe_list_flags.match(a): has_list = True; i += 1; continue
        if safe_mod_flags.match(a): i += 1; continue
        if a.startswith("-"): return False
        positional += 1
        i += 1
    if has_list: return positional == 0 and not has_query
    if has_query: return 1 <= positional <= 2
    return positional <= 1

def test_mutating_subcmd(sub, sub_args):
    if sub in ALWAYS_MUTATES: return True
    if sub in READ_ONLY: return False
    if sub == "branch":
        pat = re.compile(r"^(-l|--list|-v|-vv|-a|--all|-r|--remotes|--show-current|--contains|--no-contains|--merged|--no-merged|--column|--sort=.*|--format=.*)$")
        return any(not pat.match(a) for a in sub_args)
    if sub == "tag":
        pat = re.compile(r"^(-l|--list|-n\d*|--contains|--no-contains|--points-at|--merged|--no-merged|--column|--sort=.*|--format=.*)$")
        return any(not pat.match(a) for a in sub_args)
    if sub == "checkout": return len(sub_args) > 0
    if sub == "stash": return len(sub_args) == 0 or sub_args[0].lower() not in ("list", "show")
    if sub == "config": return not is_read_only_config_args(sub_args)
    if sub == "remote": return len(sub_args) > 0 and sub_args[0].lower() not in ("-v", "--verbose", "show", "get-url")
    if sub == "notes": return len(sub_args) > 0 and sub_args[0].lower() not in ("list", "show", "get-ref")
    if sub == "submodule": return len(sub_args) > 0 and sub_args[0].lower() not in ("status", "summary")
    if sub == "worktree": return len(sub_args) > 0 and sub_args[0].lower() != "list"
    if sub == "replace":
        pat = re.compile(r"^(-l|--list|--format=.*)$")
        return any(not pat.match(a) for a in sub_args)
    if sub == "reflog": return len(sub_args) > 0 and sub_args[0].lower() in ("expire", "delete")
    if sub == "bisect": return len(sub_args) > 0 and sub_args[0].lower() not in ("log", "view", "visualize")
    return True

def get_mutating_from_argv(argv):
    if not isinstance(argv, list) or not argv: return None
    j = 0
    while j < len(argv):
        t = str(argv[j])
        if t == "-C": j += 2; continue
        if t == "-c":
            if j + 1 >= len(argv) or not is_safe_read_config_override(argv[j + 1]): return "-c"
            j += 2; continue
        if len(t) > 2 and t.startswith("-c"):
            if not is_safe_read_config_override(t[2:]): return "-c"
            j += 1; continue
        if t == "--config-env":
            if j + 1 >= len(argv) or not is_safe_read_config_override(argv[j + 1]): return "--config-env"
            j += 2; continue
        if t.startswith("--config-env="):
            if not is_safe_read_config_override(t[13:]): return "--config-env"
            j += 1; continue
        if t.startswith(("--git-dir","--work-tree","--namespace")) or t in ("--no-pager","--bare","--paginate","-p"):
            j += 1; continue
        if t.startswith("-"): j += 1; continue
        break
    if j >= len(argv): return None
    sub = str(argv[j]).lower()
    rest = [str(x) for x in argv[j+1:]]
    return sub if test_mutating_subcmd(sub, rest) else None

def get_shell_tokens(seg):
    tokens, buf, quote = [], "", None
    for ch in seg:
        if quote:
            if ch == quote: quote = None
            else: buf += ch
        elif ch in ("\x27", "\""): quote = ch
        elif ch.isspace():
            if buf: tokens.append(buf); buf = ""
        else: buf += ch
    if buf: tokens.append(buf)
    return tokens

def resolve_cd(target, current):
    t = target.strip()
    if not t or t == "~": return current
    return os.path.abspath(t) if os.path.isabs(t) else os.path.abspath(os.path.join(current, t))

def get_mutating_git_subcommand(cmd, base):
    if not cmd or not re.search(r"\bgit(\.exe)?\b", cmd, re.I): return None
    candidates = {base}
    saturated = False
    cd_names = {"cd","chdir","sl","set-location","pushd","push-location"}
    for raw_seg in re.split(r"(?:\r?\n|\|\|?|&&?|;|`|\$\(|\))", cmd):
        seg = raw_seg.strip()
        if not seg: continue
        tokens = get_shell_tokens(seg)
        i = 0
        while i < len(tokens):
            t = tokens[i]
            if re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", t) or t in ("sudo", "env"): i += 1; continue
            break
        if i >= len(tokens): continue
        cmd_name = re.split(r"[\\/]", tokens[i])[-1].lower()
        if cmd_name in cd_names:
            j, target = i + 1, None
            while j < len(tokens):
                if tokens[j] in ("/d","--","-Path","-LiteralPath"): j += 1; continue
                target = tokens[j]; break
            if target:
                for c in list(candidates):
                    if len(candidates) >= MAX_CWD_CANDIDATES: saturated = True; break
                    candidates.add(resolve_cd(target, c))
            continue
        if cmd_name not in ("git", "git.exe"): continue
        rest = tokens[i+1:]
        sub = get_mutating_from_argv(rest)
        if sub: return (sub, rest, list(candidates), saturated)
    return None

def find_repo_root(start):
    if not start: return None
    d = os.path.abspath(start)
    while True:
        if os.path.exists(os.path.join(d, ".git")): return d
        parent = os.path.dirname(d)
        if not parent or parent == d: return None
        d = parent

def get_workspace_dir(repo_root):
    dot_git = os.path.join(repo_root, ".git")
    if os.path.isdir(dot_git): common = dot_git
    elif os.path.isfile(dot_git):
        try: lines = open(dot_git, "r", encoding="utf-8", errors="ignore").read().splitlines()
        except OSError: return None
        line = next((l for l in lines if l.startswith("gitdir: ")), None)
        if not line: return None
        gd = line[len("gitdir: "):].strip()
        wt = os.path.abspath(gd) if os.path.isabs(gd) else os.path.abspath(os.path.join(repo_root, gd))
        cd_file = os.path.join(wt, "commondir")
        if os.path.exists(cd_file):
            rel = open(cd_file, "r", encoding="utf-8", errors="ignore").read().strip()
            common = os.path.abspath(rel) if os.path.isabs(rel) else os.path.abspath(os.path.join(wt, rel))
        else:
            common = os.path.abspath(os.path.join(wt, "..", ".."))
    else: return None
    return os.path.join(os.path.dirname(common), ".sd")

def resolve_eff_cwd(argv, base):
    eff, k = base, 0
    while k < len(argv):
        t = str(argv[k])
        if t == "-C" and k + 1 < len(argv):
            v = str(argv[k+1])
            eff = os.path.abspath(v) if os.path.isabs(v) else os.path.abspath(os.path.join(eff, v))
            k += 2; continue
        if t == "-c" and k + 1 < len(argv): k += 2; continue
        if t.startswith("-"): k += 1; continue
        break
    return eff

def maybe_json(raw):
    if isinstance(raw, str):
        try: return json.loads(raw)
        except Exception: return raw
    return raw

def is_sd_managed(eff_cwd):
    root = find_repo_root(eff_cwd)
    if not root: return False
    ws = get_workspace_dir(root)
    if not ws or not os.path.exists(os.path.join(ws, "meta.json")): return False
    try: repo_id = open(os.path.join(ws, "repo-id"), "r", encoding="utf-8").read().strip()
    except OSError: repo_id = ""
    if not repo_id: return False
    hooks = os.path.join(ws, "git-hooks")
    if os.path.exists(os.path.join(hooks, ".developer-disabled")) or os.path.exists(os.path.join(hooks, ".disabled")):
        return False
    return True

def deny_reason(args_raw, base_cwd):
    obj = maybe_json(args_raw)
    sub, cwds, force = None, [], False
    if isinstance(obj, dict) and obj.get("tool") is not None:
        inner = re.split(r"[\\/]", str(obj["tool"]))[-1].lower()
        if inner not in ("git", "git.exe"): return None
        raw_args = obj.get("args")
        argv = [str(x) for x in raw_args] if isinstance(raw_args, list) else ([str(raw_args)] if raw_args is not None else [])
        cwd = str(obj["cwd"]) if obj.get("cwd") else base_cwd
        sub = get_mutating_from_argv(argv)
        cwds = [resolve_eff_cwd(argv, cwd)]
    else:
        cmd = obj if isinstance(obj, str) else (str(obj.get("command") or obj.get("cmd") or obj.get("script") or "") if isinstance(obj, dict) else "")
        if not cmd: return None
        m = get_mutating_git_subcommand(cmd, base_cwd)
        if m:
            sub, argv, raw_cwds, sat = m
            cwds = [resolve_eff_cwd(argv, c) for c in raw_cwds]
            if sat: force = True
    if not sub: return None
    if not force and not any(is_sd_managed(c) for c in cwds): return None
    rep = SD_REPLACEMENT.get(sub)
    if rep:
        return f"Raw \x27git {sub}\x27 is blocked in this sd-managed repo. Use \x27{rep}\x27 instead, or run \x27sd dev git-interlock disable -d <why>\x27 to bypass."
    return f"Raw \x27git {sub}\x27 mutates this sd-managed repo and is blocked. Use the equivalent \x27sd\x27 command, or run \x27sd dev git-interlock disable -d <why>\x27 to bypass."

try:
    data = json.loads(sys.stdin.read())
except Exception:
    write_defer()
if isinstance(data, dict) and data.get("input") is not None:
    data = data["input"]
if not isinstance(data, dict):
    write_defer()

base_cwd = str(data.get("cwd") or data.get("workingDirectory") or os.getcwd())
tool_calls = data.get("toolCalls")
if isinstance(tool_calls, list) and tool_calls:
    denies = {}
    for call in tool_calls:
        if not isinstance(call, dict) or not call.get("id"): continue
        r = deny_reason(call.get("args"), base_cwd)
        if r: denies[str(call["id"])] = r
    sys.stdout.write(json.dumps(denies) + "\n")
    sys.exit(0)

args_raw = data.get("toolArgs")
if args_raw is None: args_raw = data.get("arguments")
if args_raw is None: args_raw = data.get("tool_input")
if args_raw is None and data.get("command") is not None: args_raw = str(data["command"])
r = deny_reason(args_raw, base_cwd)
if r: write_deny(r)
write_defer()
'
fi

echo "git-safety.sh requires node or python3 on PATH" >&2
exit 1
