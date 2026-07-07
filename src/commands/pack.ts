import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readPending } from "../workspace/pending.js";
import { withLock } from "../workspace/locks.js";
import { pal } from "../git/pal.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import { detectFileType } from "../domain/fileType.js";
import { encodeManifest, facetNames, facetStem, type PackRecord } from "../pack/manifest.js";
import { writeArchive, type DpkEntry } from "../pack/zip.js";
import { buildMeta, buildPendingArchive } from "../pack/pending.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";
import { enumerateCommittedHistoryItems } from "../diff/historyTarget.js";
import { transformDiffBundleToDpk } from "../diff/dpkTransform.js";
import { readHeadDirect } from "../git/head.js";
import { currentStream, readStreams } from "../workspace/streams.js";
import { invocationWorkingDir, resolveFilesystemArtifactPath } from "./pathPolicy.js";

/**
 * sd pack <cl> [-o file.dpk] — serialize a changelist into a .dpk
 * archive that any soda or SDPack consumer can apply.
 *
 * Scope:
 *  - Pending CL by number, default CL, or submitted CL by number.
 *  - Actions: edit, add, delete. Refuses branch and integrate.
 *  - Types: text, binary. Refuses apple and symlink.
 *  - Writes only DPK record-format version 6.
 *  - Always emits a `changed` facet for non-delete records so the
 *    recipient never has to reconstruct from a normal diff.
 *
 * Output file path: defaults to <cl>.dpk in the current directory.
 */
export function registerPack(globals: SdGlobalOpts) {
  return async (cl: string | undefined, cmdOpts: { o?: string; fromDiff?: string; [key: string]: unknown }) => {
    return runCommand("pack", globals, async (ctx) => {
      const fromDiff = typeof cmdOpts.fromDiff === "string" ? cmdOpts.fromDiff : (typeof cmdOpts["from-diff"] === "string" ? cmdOpts["from-diff"] : undefined);
      const workingDir = invocationWorkingDir(globals);
      if (fromDiff) {
        const bundlePath = resolveFilesystemArtifactPath(workingDir, fromDiff);
        if (!fs.existsSync(bundlePath)) {
          throw new SodaError({ sdMessage: `soda: cannot open ${fromDiff}: file not found` });
        }
        const transform = transformDiffBundleToDpk(bundlePath);
        if (transform.records.length === 0) {
          throw new SodaError({ sdMessage: `soda: diff bundle ${fromDiff} has no files; nothing to pack.` });
        }
        const outFile = resolveFilesystemArtifactPath(workingDir, cmdOpts.o ?? `${path.basename(bundlePath, path.extname(bundlePath))}.dpk`);
        const meta = await buildMeta(ctx.repoRoot, transform.description ?? `Pack of canonical diff bundle ${path.basename(bundlePath)}`, ctx.workspaceDir);
        const manifestText = encodeManifest(meta, transform.records);
        const manifestEntry: DpkEntry = { name: "_MANIFEST", data: Buffer.from(manifestText, "utf8") };
        await writeArchive(outFile, [manifestEntry, ...transform.entries]);
        return new StructuredResult("pack", [
          {
            cl: path.basename(bundlePath, path.extname(bundlePath)),
            file: outFile,
            fileCount: transform.records.length,
            paths: transform.records.map((r) => depotToRepoRel(r.depotSpec)),
          },
        ]);
      }

      if (!cl) {
        throw new SodaError({ sdMessage: "Usage: pack <change> [-o <file.dpk>]" });
      }

      // A pending CL name (default or clonePrefix.seq) wins over rev parsing;
      // those names are never valid git revs so the namespaces are disjoint.
      // Anything else is resolved as a git commit. The canonical change id we
      // print and name the archive with is the full sha for submitted CLs.
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const isPending = cl === DEFAULT_CL || !!pending.changelists[cl];
      const submittedSha = isPending ? null : pal.history.resolveCommit(cl, ctx.repoRoot);
      if (!isPending && !submittedSha) {
        throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
      }
      const changeId = submittedSha ?? cl;
      const outFile = resolveFilesystemArtifactPath(workingDir, cmdOpts.o ?? `${changeId}.dpk`);

      const records: PackRecord[] = [];
      const entries: DpkEntry[] = [];
      let manifestText: string;

      // Hold the WORKSPACE lock across the conflict read AND the archive write.
      // buildPendingArchive returns file-backed entries whose bytes writeArchive
      // streams later; if the lock were dropped between them, a concurrent pull
      // could materialize markers into those files mid-stream. The submitted-SHA
      // branch reads git history (no worktree bytes, no conflict possible) and is
      // serialized here only incidentally; it takes no nested workspace lock.
      await withLock(ctx.workspaceDir, async () => {
        if (submittedSha) {
          await collectSubmittedRecords(submittedSha, ctx.repoRoot, records, entries);
          if (records.length === 0) {
            throw new SodaError({ sdMessage: `soda: changelist ${changeId} has no files; nothing to pack.` });
          }
          const description = await loadSubmittedDescription(submittedSha, ctx.repoRoot);
          const meta = await buildMeta(ctx.repoRoot, description, ctx.workspaceDir);
          meta.provenance = buildProvenance(ctx.repoRoot, ctx.workspaceDir, ctx.wtName, ctx.globals.journalEventId);
          manifestText = encodeManifest(meta, records);
        } else {
          const built = await buildPendingArchive(ctx.workspaceDir, ctx.wtName, ctx.repoRoot, cl);
          if (built.records.length === 0) {
            throw new SodaError({ sdMessage: `soda: changelist ${changeId} has no files; nothing to pack.` });
          }
          records.push(...built.records);
          entries.push(...built.entries);
          const meta = await buildMeta(ctx.repoRoot, pending.changelists[cl]?.description ?? `Pack of changelist ${cl}`, ctx.workspaceDir);
          meta.provenance = buildProvenance(ctx.repoRoot, ctx.workspaceDir, ctx.wtName, ctx.globals.journalEventId);
          manifestText = encodeManifest(meta, built.records);
        }

        const manifestEntry: DpkEntry = { name: "_MANIFEST", data: Buffer.from(manifestText, "utf8") };
        await writeArchive(outFile, [manifestEntry, ...entries]);
      });

      return new StructuredResult("pack", [
        {
          cl: changeId,
          file: outFile,
          fileCount: records.length,
          paths: records.map((r) => depotToRepoRel(r.depotSpec)),
        },
      ]);
    });
  };
}

function buildProvenance(repoRoot: string, workspaceDir: string, wtName: string, journalEventId: string | undefined): Record<string, string> {
  const head = readHeadDirect(repoRoot);
  const stream = currentStream(readStreams(workspaceDir), wtName);
  return {
    sourceRepoRoot: repoRoot,
    sourceWorktree: wtName,
    sourceStream: stream,
    sourceSidequest: stream === DEFAULT_STREAM ? "" : stream,
    sourceHead: head.sha ?? "",
    sourceRef: head.ref ?? "",
    journalEventId: journalEventId ?? "",
  };
}

async function collectSubmittedRecords(
  sha: string,
  repoRoot: string,
  records: PackRecord[],
  entries: DpkEntry[],
): Promise<void> {
  // git diff --name-status --no-renames sha^..sha gives one A/M/D line per
  // affected path. -z splits NUL so paths with spaces survive.
  const parents = pal.commit.revListParents(sha, repoRoot);
  if (parents.status !== 0) {
    throw new SodaError({ sdMessage: `soda: cannot inspect commit ${sha}: ${parents.stderr.trim()}` });
  }
  const parts = parents.stdout.trim().split(/\s+/);
  if (parts.length < 2) {
    throw new SodaError({ sdMessage: `soda: cannot pack initial commit ${sha} (no parent).` });
  }
  if (parts.length > 2) {
    throw new SodaError({ sdMessage: `soda: cannot pack merge commit ${sha} (has ${parts.length - 1} parents).` });
  }
  const parent = parts[1];

  const items = await enumerateCommittedHistoryItems(repoRoot, parent, sha);

  let seq = 0;
  for (const it of items) {
    const depot = `//depot/${it.repoRel}`;
    const record: PackRecord = {
      seqno: seq,
      action: it.action,
      type: it.type,
      ocd: it.ocd,
      depotSpec: depot,
      baseRev: it.baseRev,
      mappedSpec: depot,
    };
    records.push(record);

    const stem = facetStem(seq, depot, it.baseRev);
    const names = facetNames(stem);

    if (it.ocd.charAt(0) === "o" && it.oldBlob !== null) {
      entries.push({ name: names.orig, data: it.oldBlob });
    }
    if (it.ocd.charAt(1) === "c" && it.newBlob !== null) {
      entries.push({ name: names.changed, data: it.newBlob });
    }
    seq++;
  }
}

async function loadSubmittedDescription(submittedSha: string, repoRoot: string): Promise<string> {
  const r = pal.commit.logFormat(["-1", "--format=%B", submittedSha], repoRoot);
  return r.status === 0 ? r.stdout.replace(/\n+$/, "") : "";
}

// Re-exported only so the test harness can use the same path-mapping
// helper apply uses. detectFileType remains the on-disk variant.
export { depotToWorkspace, detectFileType };
