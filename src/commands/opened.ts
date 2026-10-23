import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, repoRelative, resolveFileArg, runReadCommand } from "../runtime.js";
import { resolveFileType } from "../domain/fileType.js";
import { createProgressRenderer } from "../cli/progress.js";
import { productionHost } from "../platform/host.js";
import { fileVisibleForChangelist, normalizePath, pendingRecordBlocksDefaultDiscovery, readPending, readPendingStaleOpenedDiagnostics, writeJsonAtomic } from "../workspace/pending.js";
import { pendingPath } from "../workspace/paths.js";
import { readConflicts } from "../workspace/conflicts.js";
import { conflictOwners } from "./conflictView.js";
import { ownedChunksLabel, unresolvedChunkWarnings } from "../chunks/display.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { emitAutoDiscoveryWarnings, streamDefaultDiscovery } from "../reconcile/autoDiscovery.js";
import { retireConsumedOpened } from "../reconcile/selfHeal.js";
import { DEFAULT_CL } from "../domain/types.js";
import { isRuntimeString } from "../domain/runtime-type.js";
import { OPENED_COLLAPSE_THRESHOLD, createOpenedCollapse } from "./openedCollapse.js";

interface OpenedFile {
  path: string;
  rev: string;
  action: string;
  type: string;
  chunks?: string;
}

interface OpenedCandidate {
  rel: string;
  action: string;
  type: string;
  depotPath: string;
  workspacePath: string;
  haveRev: string;
  dirKey: string;
}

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
    .find((value): value is string => isRuntimeString(value) && value.length > 0);
  const metadata: OpenedBlockMetadata = {
    blockedOperations: submitBlocks.length > 0 ? ["submit"] : [],
  };
  if (reason !== undefined) {
    metadata.reason = reason;
  }
  return metadata;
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
      // a case-insensitive filesystem still selects the subtree. An empty scope
      // means the whole repo.
      const scopeRelNorm = normalizePath(scopeRel);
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
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      // Skip only records that block default discovery. Workspace paths avoid
      // duplicate listings, while depot paths keep a moved file associated with
      // its existing owner. Named chunk records with visible default-owned
      // changes stay discoverable so historical records cannot hide fallbacks.
      const skipKeys = new Set<string>();
      const skipDepots = new Set<string>();
      for (const [cl, ch] of Object.entries(pending.changelists)) {
        for (const f of ch.files) {
          if (!pendingRecordBlocksDefaultDiscovery(pending, ctx.repoRoot, cl, f)) {
            continue;
          }
          skipKeys.add(normalizePath(f.workspacePath));
          skipDepots.add(f.depotPath);
        }
      }
      let discoveryWarnings: string[] = [];
      try {
        const cls: string[] = cmdOpts.c
          ? [cmdOpts.c]
          : Object.keys(pending.changelists);

        for (const cl of cls) {
          const ch = pending.changelists[cl];
          if (!ch) {
            continue;
          }

          const description = (ch.description ?? "").split(/\r?\n/)[0] || "";
          const blockMetadata = readOpenedBlockMetadata(ch);

          // One pass counts opened files per immediate child directory under the
          // scope and buffers only the files in directories that have not yet
          // collapsed. Held pending files are considered first, then streamed
          // auto-discovered files, matching the order the merged changelist used.
          const collapse = createOpenedCollapse<OpenedCandidate>(scopeRel);
          const consider = collapse.consider;

          for (const f of ch.files) {
            if (!fileVisibleForChangelist(pending, ctx.repoRoot, cl, f)) {
              continue;
            }
            consider({
              rel: depotToRepoRel(f.depotPath),
              action: f.action,
              type: f.type,
              depotPath: f.depotPath,
              workspacePath: f.workspacePath,
              haveRev: f.haveRev ?? "0",
              dirKey: "",
            });
          }

          // Only the default changelist receives auto-discovered untracked work,
          // so only it needs the streamed enumeration. Named changelists list
          // their explicit pending files alone.
          if (cl === DEFAULT_CL) {
            const streamed = await streamDefaultDiscovery(
              ctx.repoRoot,
              scopeRel || undefined,
              skipKeys,
              skipDepots,
              (d) => {
                consider({
                  rel: d.rel,
                  action: d.action,
                  type: d.type,
                  depotPath: d.depot,
                  workspacePath: d.abs,
                  haveRev: d.action === "add" ? "0" : "head",
                  dirKey: "",
                });
              },
              emitProgress,
            );
            discoveryWarnings = streamed.warnings;
            // Rebase explicit records whose file moved to a new workspace path,
            // mirroring the merged-pending path. A rebase from a full (unscoped)
            // view is authoritative and persisted; a scoped view is partial and
            // read-only, so it never writes.
            if (streamed.rebase.size > 0) {
              let rebased = false;
              for (const other of Object.values(pending.changelists)) {
                for (const f of other.files) {
                  if (f.auto === true) {
                    continue;
                  }
                  const abs = streamed.rebase.get(f.depotPath);
                  if (abs !== undefined && normalizePath(f.workspacePath) !== normalizePath(abs)) {
                    f.workspacePath = abs;
                    rebased = true;
                  }
                }
              }
              if (rebased && scopeRel === "") {
                writeJsonAtomic(pendingPath(ctx.workspaceDir, ctx.wtName), pending);
              }
            }
          }

          const { buffered, collapsedDirs, visibleCount } = collapse.snapshot();

          // A changelist only shows up while it still owns at least one opened
          // file inside the active scope.
          if (visibleCount === 0) {
            continue;
          }

          // Resolving the display type sniffs file content, so bound it. Past the
          // collapse threshold fall back to the discovery-time type, which needs
          // no I/O, so a pathological flat directory never re-reads a million
          // files.
          const exactType = buffered.length <= OPENED_COLLAPSE_THRESHOLD;

          const files: OpenedFile[] = [];
          for (const c of buffered) {
            const rev = c.haveRev === "0" ? "1" : "head";
            const chunks = ownedChunksLabel(pending.chunkOwnership, ctx.repoRoot, c.depotPath, c.workspacePath, c.action, c.type, cl);
            const type = c.action === "delete" || !exactType ? c.type : resolveFileType(c.workspacePath);
            const file: OpenedFile = {
              path: c.rel,
              rev,
              action: c.action,
              type,
            };
            if (chunks) {
              file.chunks = chunks;
            }
            files.push(file);
          }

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

      const diagnostics = readPendingStaleOpenedDiagnostics(pending, ctx.repoRoot).filter((d) => inScope(d.path));
      emitAutoDiscoveryWarnings(discoveryWarnings);
      for (const w of unresolvedChunkWarnings(pending.chunkOwnership, ctx.repoRoot)) {
        process.stderr.write(`${w}\n`);
      }

      return new StructuredResult("opened", { changelists, conflicts, diagnostics });
    });
  };
}
