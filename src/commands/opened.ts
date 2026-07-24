import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, repoRelative, resolveFileArg, runReadCommand } from "../runtime.js";
import { resolveFileType } from "../domain/fileType.js";
import { createProgressRenderer } from "../cli/progress.js";
import { productionHost } from "../platform/host.js";
import { fileVisibleForChangelist, normalizePath, readPending, readPendingStaleOpenedDiagnostics } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { conflictOwners } from "./conflictView.js";
import { ownedChunksLabel, unresolvedChunkWarnings } from "../chunks/display.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { emitAutoDiscoveryWarnings, previewAutoDiscoveredPending } from "../reconcile/autoDiscovery.js";
import { retireConsumedOpened } from "../reconcile/selfHeal.js";

interface OpenedFile {
  path: string;
  rev: string;
  action: string;
  type: string;
  chunks?: string;
}

// A directory holding more than this many opened files collapses to a single
// summary line in `sd opened` output. Drill into it with `sd opened <dir>`.
const COLLAPSE_THRESHOLD = 1024;

interface CollapsedDir {
  dir: string;
  count: number;
}

interface OpenedBlockMetadata {
  blockedOperations: string[];
  reason?: string;
  markedAt?: string;
}

interface OpenedChangelist {
  cl: string;
  description: string;
  files: OpenedFile[];
  collapsedDirs?: CollapsedDir[];
  blockedOperations?: string[];
  reason?: string;
  markedAt?: string;
}

interface OpenedConflict {
  path: string;
  cls: string[];
}

/**
 * sd opened [-c <cl>] [-a] — the pending-changelist view.
 *
 * Default: list every opened file across every changelist (matches real SD
 * behavior — `sd opened` is client-wide). With -c <cl>, scope to that CL.
 * -a is a backward-compat no-op (was previously needed to widen the
 * default-only view; default is now already all CLs).
 *
 * The structured output nests files under their owning changelist:
 * `data.changelists[].files[]`. Empty changelists are omitted entirely, so the
 * pending surface only exposes CLs that still have files. Carried conflicts are
 * a sibling concern and live in a top-level `data.conflicts[]` (a conflict can
 * be owned by more than one changelist, so it is not nested under a single CL).
 */
function readOpenedBlockMetadata(ch: { blocks?: Array<{ op?: string; reason?: string | null }> | undefined }): OpenedBlockMetadata {
  const blocks = Array.isArray(ch.blocks) ? ch.blocks : [];
  const submitBlocks = blocks.filter((block) => block?.op === "submit");
  const reason = submitBlocks
    .map((block) => block.reason)
    .find((value): value is string => typeof value === "string" && value.length > 0);
  return {
    blockedOperations: submitBlocks.length > 0 ? ["submit"] : [],
    ...(reason !== undefined ? { reason } : {}),
  };
}

export function registerOpened(globals: SdGlobalOpts) {
  return async (pathArg: string | undefined, cmdOpts: { c?: string; a?: boolean }) => {
    return runReadCommand("opened", globals, async (ctx) => {
      await retireConsumedOpened(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
      // A path argument scopes the whole command to one subtree: git only walks
      // that subtree, and only entries under it are shown. Resolving to "" (the
      // repo root) means unscoped. A scoped preview is read-only and never
      // persists, so the global opened set outside the scope stays untouched.
      const scopeRel = pathArg !== undefined ? repoRelative(resolveFileArg(pathArg, ctx), ctx) : "";
      // Scope matching goes through normalizePath so a mistyped-case argument on
      // a case-insensitive filesystem still selects the subtree, and depth is
      // counted in path segments so stripping the scope prefix never depends on
      // raw string length. An empty scope means the whole repo.
      const scopeRelNorm = normalizePath(scopeRel);
      const scopeDepth = scopeRel ? scopeRel.split("/").length : 0;
      const inScope = (rel: string): boolean => {
        if (!scopeRelNorm) {
          return true;
        }
        const n = normalizePath(rel);
        return n === scopeRelNorm || n.startsWith(`${scopeRelNorm}/`);
      };
      // Sync-style stderr progress. On a pathological worktree the scan and
      // changelist build take many seconds, so emit phase milestones to stderr
      // (never stdout, which stays JSON-only) so the caller sees live movement.
      const io = globals.host ?? productionHost;
      const renderer = createProgressRenderer({
        err: {
          write: (chunk: string) => {
            io.err(chunk);
            return true;
          },
        },
        isTTY: process.stderr.isTTY,
        columns: process.stderr.columns,
      });
      const emitProgress = (message: string): void => {
        renderer.emit({ command: "opened", phase: "scan", message });
      };

      const changelists: OpenedChangelist[] = [];
      const conflicts: OpenedConflict[] = [];
      // Every progress-emitting step runs inside this try so the renderer is
      // always torn down in the finally, even on an exception, and so warnings
      // are emitted only after the progress line closes. Emitting a warning
      // while the spinner is still live would interleave with or overwrite it.
      let preview: ReturnType<typeof previewAutoDiscoveredPending>;
      try {
        preview = previewAutoDiscoveredPending(
          readPending(ctx.workspaceDir, ctx.wtName),
          ctx.repoRoot,
          scopeRel || undefined,
          emitProgress,
        );
        const pending = preview.pending;

        const cls: string[] = cmdOpts.c
          ? [cmdOpts.c]
          : Object.keys(pending.changelists);

        if (preview.large) {
          emitProgress("formatting output");
        }

        for (const cl of cls) {
          const ch = pending.changelists[cl];
          if (!ch) {
            continue;
          }

          const description = (ch.description ?? "").split(/\r?\n/)[0] || "";
          const blockMetadata = readOpenedBlockMetadata(ch);

          // Visible + in-scope pending files, each tagged with its repo-relative
          // path so scope filtering and directory collapse share one pass.
          const visible: { f: (typeof ch.files)[number]; rel: string }[] = [];
          for (const f of ch.files) {
            if (!fileVisibleForChangelist(pending, ctx.repoRoot, cl, f)) {
              continue;
            }
            const rel = depotToRepoRel(f.depotPath);
            if (!inScope(rel)) {
              continue;
            }
            visible.push({ f, rel });
          }

          // A named/numbered CL only shows up while it still owns at least one
          // opened file inside the active scope.
          if (visible.length === 0) {
            continue;
          }

          // Count opened files per immediate child directory under the scope. A
          // child dir over the threshold renders as one summary line instead of
          // thousands of entries. Grouping is by path segment so it is immune to
          // NFC length changes, and the count key is case-folded so case-variant
          // paths merge while the displayed dir keeps its on-disk casing. Files
          // sitting directly in the scope dir, and child dirs under the threshold,
          // are always listed individually.
          const groups = new Map<string, { dir: string; count: number }>();
          for (const { rel } of visible) {
            const segs = rel.split("/");
            if (segs.length <= scopeDepth + 1) {
              continue;
            }
            const dir = segs.slice(0, scopeDepth + 1).join("/");
            const key = normalizePath(dir);
            const entry = groups.get(key);
            if (entry) {
              entry.count += 1;
            } else {
              groups.set(key, { dir, count: 1 });
            }
          }
          const collapsedKeys = new Set<string>();
          for (const [key, entry] of groups) {
            if (entry.count > COLLAPSE_THRESHOLD) {
              collapsedKeys.add(key);
            }
          }

          const isCollapsed = (rel: string): boolean => {
            const segs = rel.split("/");
            if (segs.length <= scopeDepth + 1) {
              return false;
            }
            return collapsedKeys.has(normalizePath(segs.slice(0, scopeDepth + 1).join("/")));
          };
          const listable = visible.filter(({ rel }) => !isCollapsed(rel));

          // Resolving the display type sniffs file content, so bound it. Collapse
          // already caps subdirectories, but a scope whose direct files exceed the
          // threshold (a pathological flat directory) would otherwise re-read a
          // million files and repeat the hang this command exists to avoid. Past
          // that point fall back to the discovery-time type, which needs no I/O.
          const exactType = listable.length <= COLLAPSE_THRESHOLD;

          const files: OpenedFile[] = [];
          for (const { f, rel } of listable) {
            const rev = f.haveRev === "0" ? "1" : "head";
            const chunks = ownedChunksLabel(pending.chunkOwnership, ctx.repoRoot, f.depotPath, f.workspacePath, f.action, f.type, cl);
            const type = f.action === "delete" || !exactType ? f.type : resolveFileType(f.workspacePath);
            const file: OpenedFile = {
              path: rel,
              rev,
              action: f.action,
              type,
            };
            if (chunks) {
              file.chunks = chunks;
            }
            files.push(file);
          }

          const collapsedDirs: CollapsedDir[] = [...collapsedKeys]
            .map((key) => groups.get(key)!)
            .map((entry) => ({ dir: entry.dir, count: entry.count }))
            .sort((a, b) => a.dir.localeCompare(b.dir));

          const blockRecord: OpenedChangelist = {
            cl,
            description,
            files,
          };
          if (collapsedDirs.length > 0) {
            blockRecord.collapsedDirs = collapsedDirs;
          }
          if (blockMetadata.blockedOperations.length > 0) {
            blockRecord.blockedOperations = blockMetadata.blockedOperations;
          }
          if (blockMetadata.reason !== undefined) {
            blockRecord.reason = blockMetadata.reason;
          }
          if (blockMetadata.markedAt !== undefined) {
            blockRecord.markedAt = blockMetadata.markedAt;
          }
          changelists.push(blockRecord);
        }

        const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
        const scoped = (cmdOpts.c
          ? carried.filter((c) => conflictOwners(pending, c).includes(cmdOpts.c!))
          : carried
        ).filter((c) => inScope(c.path));
        for (const c of scoped) {
          conflicts.push({ path: c.path, cls: conflictOwners(pending, c) });
        }
      } finally {
        // Close the progress line before any warnings or the JSON result so the
        // final stderr state is clean, even if the build above threw.
        renderer.done();
      }

      const pending = preview.pending;
      const diagnostics = readPendingStaleOpenedDiagnostics(pending, ctx.repoRoot).filter((d) => inScope(d.path));
      emitAutoDiscoveryWarnings(preview.warnings);
      for (const w of unresolvedChunkWarnings(pending.chunkOwnership, ctx.repoRoot)) {
        process.stderr.write(`${w}\n`);
      }

      return new StructuredResult("opened", { changelists, conflicts, diagnostics });
    });
  };
}
