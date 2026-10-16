import path from "node:path";
import { fs } from "../platform/hostFs.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { structured } from "../domain/StructuredResult.js";
import { resetLocalConfigCache } from "../git/configCache.js";
import { runGlobalCommand } from "../runtime.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import { uninstallGitInterlock } from "../git/interlock.js";
import { removeRepoSidequestEntries, type RepoSidequestRemovalItem } from "../workspace/globalSidequests.js";

export interface UninitItem {
  kind: "core.hooksPath" | "hook" | "sidequest-registry" | "sidequest-worktree" | "workspace";
  path: string | null;
  status: "removed" | "retained" | "skipped";
  reason?: string;
  error?: string;
}

export interface UninitResultData {
  repoRoot: string;
  workspaceDir: string;
  items: UninitItem[];
  removed: number;
  retained: number;
  skipped: number;
}

function itemCounts(items: UninitItem[]): Pick<UninitResultData, "removed" | "retained" | "skipped"> {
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

function toItem(kind: UninitItem["kind"], path: string | null, status: UninitItem["status"], reason?: string, error?: string): UninitItem {
  return { kind, path, status, reason, error };
}

export function registerUninit(globals: SdGlobalOpts) {
  return async () => {
    return runGlobalCommand("uninit", globals, async () => {
      const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
      const workspaceDir = repoWorkspaceDir(repoRoot);
      const homeDir = globals.host?.homeDir?.();

      resetLocalConfigCache();
      const interlockReport = uninstallGitInterlock(repoRoot);
      const items: UninitItem[] = [...interlockReport.items.map((item) => toItem(
        /* SAFETY: asserted as UninitItem["kind"]. */ item.kind as UninitItem["kind"],
        item.path,
        /* SAFETY: asserted as UninitItem["status"]. */ item.status as UninitItem["status"],
        item.reason,
        item.error,
      ))];

      let sidequestEntries: RepoSidequestRemovalItem[] = [];
      try {
        sidequestEntries = await removeRepoSidequestEntries(homeDir, repoRoot);
      } catch (err) {
        throw new Error(`could not remove repo sidequest registry entries: ${(/* SAFETY: asserted as Error. */ err as Error).message}`);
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
          items.push(toItem("sidequest-worktree", resolved, "retained", entry.name, (/* SAFETY: asserted as Error. */ err as Error).message));
        }
      }

      if (fs.existsSync(workspaceDir)) {
        try {
          fs.rmSync(workspaceDir, { recursive: true, force: true });
          items.push(toItem("workspace", workspaceDir, "removed"));
        } catch (err) {
          throw new Error(`could not remove workspace dir ${workspaceDir}: ${(/* SAFETY: asserted as Error. */ err as Error).message}`);
        }
      } else {
        items.push(toItem("workspace", workspaceDir, "skipped", "workspace dir missing"));
      }

      const counts = itemCounts(items);
      return structured("uninit", /* SAFETY: asserted as UninitResultData. */ {
        repoRoot,
        workspaceDir,
        items,
        ...counts,
      } as UninitResultData);
    }, undefined, "exclusive");
  };
}
