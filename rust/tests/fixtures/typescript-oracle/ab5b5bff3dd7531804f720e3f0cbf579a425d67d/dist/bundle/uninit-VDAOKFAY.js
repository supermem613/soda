import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  runGlobalCommand
} from "./chunk-IPXSZ7BA.js";
import {
  removeRepoSidequestEntries
} from "./chunk-EV4QPXXP.js";
import {
  uninstallGitInterlock
} from "./chunk-25AFDZPO.js";
import {
  resetLocalConfigCache
} from "./chunk-3MS64B5W.js";
import {
  findRepoRoot,
  repoWorkspaceDir
} from "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  structured
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/uninit.ts
import path from "node:path";
function itemCounts(items) {
  return items.reduce((acc, item) => {
    if (item.status === "removed") {
      acc.removed += 1;
    } else if (item.status === "retained") {
      acc.retained += 1;
    } else {
      acc.skipped += 1;
    }
    return acc;
  }, { removed: 0, retained: 0, skipped: 0 });
}
function toItem(kind, path2, status, reason, error) {
  return { kind, path: path2, status, reason, error };
}
function registerUninit(globals) {
  return async () => {
    return runGlobalCommand("uninit", globals, async () => {
      const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
      const workspaceDir = repoWorkspaceDir(repoRoot);
      const homeDir = globals.host?.homeDir?.();
      resetLocalConfigCache();
      const interlockReport = uninstallGitInterlock(repoRoot);
      const items = [...interlockReport.items.map((item) => toItem(
        /* SAFETY: asserted as UninitItem["kind"]. */
        item.kind,
        item.path,
        /* SAFETY: asserted as UninitItem["status"]. */
        item.status,
        item.reason,
        item.error
      ))];
      let sidequestEntries = [];
      try {
        sidequestEntries = await removeRepoSidequestEntries(homeDir, repoRoot);
      } catch (err) {
        throw new Error(`could not remove repo sidequest registry entries: ${/* SAFETY: asserted as Error. */
        err.message}`);
      }
      if (sidequestEntries.length > 0) {
        items.push(...sidequestEntries.map((entry) => toItem("sidequest-registry", entry.path, "removed", entry.name)));
      } else {
        items.push(toItem("sidequest-registry", null, "skipped", "no matching repo entries"));
      }
      for (const entry of sidequestEntries) {
        if (!entry.path) {
          items.push(toItem("sidequest-worktree", null, "skipped", entry.name, "missing worktree path"));
          continue;
        }
        const resolved = path.resolve(entry.path);
        if (!fs.existsSync(resolved)) {
          items.push(toItem("sidequest-worktree", resolved, "skipped", entry.name, "path missing"));
          continue;
        }
        try {
          fs.rmSync(resolved, { recursive: true, force: true });
          items.push(toItem("sidequest-worktree", resolved, "removed", entry.name));
        } catch (err) {
          items.push(toItem(
            "sidequest-worktree",
            resolved,
            "retained",
            entry.name,
            /* SAFETY: asserted as Error. */
            err.message
          ));
        }
      }
      if (fs.existsSync(workspaceDir)) {
        try {
          fs.rmSync(workspaceDir, { recursive: true, force: true });
          items.push(toItem("workspace", workspaceDir, "removed"));
        } catch (err) {
          throw new Error(`could not remove workspace dir ${workspaceDir}: ${/* SAFETY: asserted as Error. */
          err.message}`);
        }
      } else {
        items.push(toItem("workspace", workspaceDir, "skipped", "workspace dir missing"));
      }
      const counts = itemCounts(items);
      return structured(
        "uninit",
        /* SAFETY: asserted as UninitResultData. */
        {
          repoRoot,
          workspaceDir,
          items,
          ...counts
        }
      );
    });
  };
}
export {
  registerUninit
};
