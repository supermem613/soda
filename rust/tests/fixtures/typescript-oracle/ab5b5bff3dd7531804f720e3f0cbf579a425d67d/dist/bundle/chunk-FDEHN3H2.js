import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ensureRepoIdentity
} from "./chunk-FUS2ZEMR.js";
import {
  ConfigResolver,
  readMeta,
  writeMeta
} from "./chunk-IPXSZ7BA.js";
import {
  firstCommit,
  mutateStreams,
  originUrl,
  withLock
} from "./chunk-EV4QPXXP.js";
import {
  inspectGitInterlock,
  installGitInterlock
} from "./chunk-25AFDZPO.js";
import {
  clonePrefixFor,
  ensureRepoLayout,
  ensureSdExcluded,
  mainGitDir,
  readRemoteHeadBranchDirect,
  repoWorkspaceDir,
  runWindowsAttrib,
  worktreeName
} from "./chunk-5OFI3CXK.js";
import {
  fs,
  isRealHostFs
} from "./chunk-3HOS3ZNI.js";
import {
  isRuntimeNumber
} from "./chunk-2XO6535U.js";

// src/workspace/fsParity.ts
import path from "node:path";
var EXCLUDE_LINE = "/.sd/";
function defaultReadAttrib(targetPath) {
  const result = runWindowsAttrib([targetPath]);
  if (result.error) {
    return { ok: false, stdout: "", error: result.error.message };
  }
  if (isRuntimeNumber(result.status) && result.status !== 0) {
    return { ok: false, stdout: "", error: result.stderr.trim() || `attrib exited ${result.status}` };
  }
  return { ok: true, stdout: result.stdout };
}
function defaultSetHidden(targetPath) {
  const result = runWindowsAttrib(["+H", targetPath]);
  if (result.error) {
    return { ok: false, error: result.error.message };
  }
  if (isRuntimeNumber(result.status) && result.status !== 0) {
    return { ok: false, error: result.stderr.trim() || `attrib +H exited ${result.status}` };
  }
  return { ok: true };
}
function attribStdoutHasHidden(stdout) {
  const line = stdout.split(/\r?\n/).map((entry) => entry.trimEnd()).find((entry) => entry.length > 0) ?? "";
  if (line.length === 0) {
    return false;
  }
  const pathMatch = line.match(/\s{2,}((?:[A-Za-z]:\\|\\\\).+)$/);
  const attrField = pathMatch ? line.slice(0, line.length - pathMatch[1].length) : line.slice(0, 24);
  return /H/.test(attrField);
}
function excludeFilePath(repoRoot) {
  return path.join(mainGitDir(repoRoot), "info", "exclude");
}
function isSdExcludePresent(repoRoot) {
  let body = "";
  try {
    body = fs.readFileSync(excludeFilePath(repoRoot), "utf8");
  } catch {
    return false;
  }
  return body.split(/\r?\n/).some((line) => line.trim() === EXCLUDE_LINE);
}
function describeWorkspace(workspaceDir) {
  try {
    const stat = fs.lstatSync(workspaceDir);
    return {
      workspaceExists: true,
      workspaceIsDirectory: stat.isDirectory() || stat.isSymbolicLink(),
      workspaceIsSymlink: stat.isSymbolicLink()
    };
  } catch {
    return {
      workspaceExists: false,
      workspaceIsDirectory: false,
      workspaceIsSymlink: false
    };
  }
}
function inspectWorkspaceFsParity(repoRoot, deps = {}) {
  const platform = deps.platform ?? process.platform;
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const excludePresent = isSdExcludePresent(repoRoot);
  const workspaceInfo = describeWorkspace(workspaceDir);
  const issues = [];
  if (!excludePresent) {
    issues.push("missing /.sd/ in .git/info/exclude");
  }
  const hiddenRequired = platform === "win32" && isRealHostFs() && workspaceInfo.workspaceExists && workspaceInfo.workspaceIsDirectory && !workspaceInfo.workspaceIsSymlink;
  let hiddenPresent = !hiddenRequired;
  if (hiddenRequired) {
    const readAttrib = deps.readAttrib ?? defaultReadAttrib;
    const read = readAttrib(workspaceDir);
    if (!read.ok) {
      issues.push(`could not read Windows attributes for .sd: ${read.error ?? "unknown error"}`);
      hiddenPresent = false;
    } else {
      hiddenPresent = attribStdoutHasHidden(read.stdout);
      if (!hiddenPresent) {
        issues.push(".sd is missing the Windows Hidden attribute");
      }
    }
  } else if (platform === "win32" && isRealHostFs() && workspaceInfo.workspaceIsSymlink) {
    issues.push(".sd is a symlink/reparse target; Hidden is not applied");
  }
  return {
    workspaceDir,
    excludePresent,
    hiddenRequired,
    hiddenPresent,
    workspaceExists: workspaceInfo.workspaceExists,
    workspaceIsDirectory: workspaceInfo.workspaceIsDirectory,
    workspaceIsSymlink: workspaceInfo.workspaceIsSymlink,
    issues,
    ok: issues.length === 0
  };
}
function ensureWorkspaceFsParity(repoRoot, deps = {}) {
  ensureSdExcluded(repoRoot);
  const platform = deps.platform ?? process.platform;
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const workspaceInfo = describeWorkspace(workspaceDir);
  if (platform === "win32" && isRealHostFs() && workspaceInfo.workspaceExists && workspaceInfo.workspaceIsDirectory && !workspaceInfo.workspaceIsSymlink) {
    const readAttrib = deps.readAttrib ?? defaultReadAttrib;
    const setHidden = deps.setHidden ?? defaultSetHidden;
    const read = readAttrib(workspaceDir);
    const alreadyHidden = read.ok && attribStdoutHasHidden(read.stdout);
    if (!alreadyHidden) {
      setHidden(workspaceDir);
    }
  }
  return inspectWorkspaceFsParity(repoRoot, deps);
}

// src/workspace/initialize.ts
async function initializeOrAdopt(repoRoot, opts = {}) {
  ensureSdExcluded(repoRoot);
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const firstCommitSha = firstCommit(repoRoot);
  const url = originUrl(repoRoot);
  const meta = await withLock(workspaceDir, async () => {
    ensureRepoIdentity(repoRoot);
    ensureRepoLayout(workspaceDir, wtName);
    let meta2 = readMeta(workspaceDir);
    if (!meta2) {
      const prefix = clonePrefixFor(firstCommitSha, repoRoot);
      const now = (/* @__PURE__ */ new Date()).toISOString();
      meta2 = {
        version: 1,
        repoId: prefix,
        repoPath: repoRoot,
        originUrl: url,
        firstCommitSha,
        createdAt: now,
        lastUsed: now,
        clonePrefix: prefix
      };
      writeMeta(workspaceDir, meta2);
    } else {
      let changed = false;
      const nextMeta = { ...meta2 };
      if (nextMeta.repoPath !== repoRoot) {
        nextMeta.repoPath = repoRoot;
        changed = true;
      }
      if (url !== null && url !== nextMeta.originUrl) {
        nextMeta.originUrl = url;
        changed = true;
      }
      if (firstCommitSha !== null && firstCommitSha !== nextMeta.firstCommitSha) {
        nextMeta.firstCommitSha = firstCommitSha;
        changed = true;
      }
      if (changed) {
        meta2 = nextMeta;
        writeMeta(workspaceDir, meta2);
      }
    }
    if (!inspectGitInterlock(repoRoot).healthy) {
      installGitInterlock(repoRoot);
    }
    await new ConfigResolver({ repoRoot, workspaceDir, homeDir: opts.homeDir }).materializeRepoDefaults(meta2.originUrl);
    ensureWorkspaceFsParity(repoRoot);
    return meta2;
  });
  const defaultBranch = readRemoteHeadBranchDirect(repoRoot);
  if (defaultBranch) {
    await mutateStreams(workspaceDir, (streams) => {
      streams.defaultBranch = defaultBranch;
    });
  }
  return meta;
}

export {
  inspectWorkspaceFsParity,
  ensureWorkspaceFsParity,
  initializeOrAdopt
};
