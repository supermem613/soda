import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, runCommand, runReadCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readPending } from "../workspace/pending.js";
import { withLock } from "../workspace/locks.js";
import { pal } from "../git/pal.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import { detectFileType } from "../domain/fileType.js";
import { decodeManifest, encodeManifest, facetNames, facetStem, type PackRecord } from "../pack/manifest.js";
import { readArchive, writeArchive, type DpkEntry } from "../pack/zip.js";
import { buildMeta, buildPendingArchive } from "../pack/pending.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";
import { enumerateCommittedHistoryItems } from "../diff/historyTarget.js";
import { transformDiffBundleToDpk } from "../diff/dpkTransform.js";
import { readHeadDirect } from "../git/head.js";
import { currentStream, readStreams } from "../workspace/streams.js";
import { invocationWorkingDir, resolveFilesystemArtifactPath } from "./pathPolicy.js";
import { resolvePendingClOperand } from "../workspace/resolveOperand.js";
import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";

/**
 * sd pack [change] [-o file.dpk] — serialize a changelist into a .dpk
 * archive that soda and other DPK tooling can apply.
 * When change is omitted, resolve to the non-empty default CL, else the sole
 * non-empty pending CL.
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
type PackCommandOpts = { a?: boolean; o?: string; fromDiff?: string; inspect?: string; verify?: string; [key: string]: JsonValue | undefined };

export function registerPack(globals: SdGlobalOpts) {
  return async (cl: string | undefined, cmdOpts: PackCommandOpts) => {
    const inspectFile = isRuntimeString(cmdOpts.inspect) ? cmdOpts.inspect : undefined;
    const verifyFile = isRuntimeString(cmdOpts.verify) ? cmdOpts.verify : undefined;
    const inspectMode = inspectFile !== undefined;
    const verifyMode = verifyFile !== undefined;
    const modeCount = Number(inspectMode) + Number(verifyMode);

    if (inspectMode || verifyMode) {
      return runReadCommand("pack", globals, async () => {
        const fromDiff = isRuntimeString(cmdOpts.fromDiff) ? cmdOpts.fromDiff : (isRuntimeString(cmdOpts["from-diff"]) ? cmdOpts["from-diff"] : undefined);
        const workingDir = invocationWorkingDir(globals);
        if (modeCount > 1) {
          throw new SodaError({ sdMessage: "Usage: pack -i <file.dpk> | pack -v <file.dpk>" });
        }
        if (cl || cmdOpts.a || cmdOpts.o || fromDiff) {
          throw new SodaError({ sdMessage: "Usage: pack -i <file.dpk> | pack -v <file.dpk>" });
        }
        return await inspectOrVerifyPack(workingDir, inspectFile, verifyFile);
      });
    }

    return runCommand("pack", globals, async (ctx) => {
      const fromDiff = isRuntimeString(cmdOpts.fromDiff) ? cmdOpts.fromDiff : (isRuntimeString(cmdOpts["from-diff"]) ? cmdOpts["from-diff"] : undefined);
      const workingDir = invocationWorkingDir(globals);

      if (cmdOpts.a && (cl !== undefined || fromDiff)) {
        throw new SodaError({ sdMessage: "Usage: pack -a [-o <file.dpk>]. Do not combine -a with a change or -p." });
      }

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

      // A pending CL name (default or clonePrefix.seq) wins over rev parsing;
      // those names are never valid git revs so the namespaces are disjoint.
      // Anything else is resolved as a git commit. The canonical change id we
      // print and name the archive with is the full sha for submitted CLs.
      // Omitted change uses the unambiguous pending-CL resolver (not commits).
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      let changeOperand = cmdOpts.a ? "all" : isRuntimeString(cl) ? cl.trim() : "";
      let inferred = false;
      if (!changeOperand) {
        const resolved = resolvePendingClOperand(undefined, pending, { commandHint: "sd pack" });
        changeOperand = resolved.cl;
        inferred = resolved.inferred;
      }
      const isPending = cmdOpts.a || changeOperand === DEFAULT_CL || !!pending.changelists[changeOperand];
      const submittedSha = isPending ? null : pal.history.resolveCommit(changeOperand, ctx.repoRoot);
      if (!isPending && !submittedSha) {
        throw new SodaError({ sdMessage: `Change ${changeOperand} unknown.` });
      }
      const changeId = submittedSha ?? changeOperand;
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
          const built = await buildPendingArchive(ctx.workspaceDir, ctx.wtName, ctx.repoRoot, cmdOpts.a ? undefined : changeOperand);
          if (built.records.length === 0) {
            throw new SodaError({ sdMessage: `soda: changelist ${changeId} has no files; nothing to pack.` });
          }
          records.push(...built.records);
          entries.push(...built.entries);
          const meta = await buildMeta(
            ctx.repoRoot,
            cmdOpts.a ? "Pack of all pending changelists" : pending.changelists[changeOperand]?.description ?? `Pack of changelist ${changeOperand}`,
            ctx.workspaceDir,
          );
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
          inferred,
        },
      ]);
    });
  };
}

async function inspectOrVerifyPack(workingDir: string, inspectFile: string | undefined, verifyFile: string | undefined): Promise<StructuredResult> {
  const inspectMode = inspectFile !== undefined;
  const target = resolveFilesystemArtifactPath(workingDir, inspectFile ?? verifyFile ?? "");
  if (!fs.existsSync(target)) {
    throw new SodaError({ sdMessage: `soda: cannot open ${inspectFile ?? verifyFile}: file not found` });
  }
  const archiveEntries = await loadArchive(target, inspectFile ?? verifyFile ?? "");
  const manifestText = archiveEntries.get("_MANIFEST");
  if (!manifestText) {
    throw new SodaError({ sdMessage: `soda: invalid .dpk archive ${inspectFile ?? verifyFile}: missing _MANIFEST` });
  }
  type DecodedValueContract = { meta: unknown; records: PackRecord[] };
let decoded: DecodedValueContract;
  try {
    decoded = decodeManifest(manifestText.toString("utf8"));
  } catch (err) {
    throw new SodaError({ sdMessage: `soda: invalid .dpk archive ${inspectFile ?? verifyFile}: ${String(err)}` });
  }
  validateArchivePayloads(decoded.records, archiveEntries);
  const summary = inspectMode ? formatInspectSummary(target, decoded, archiveEntries) : formatVerifySummary(target, decoded, archiveEntries);
  return new StructuredResult("pack", [{
    kind: inspectMode ? "inspect" : "verify",
    file: target,
    summary,
  }]);
}

function formatInspectSummary(dpkPath: string, decoded: { meta: unknown; records: PackRecord[] }, archiveEntries: Map<string, Buffer>): string {
  const identity = describePackageIdentity(decoded.meta);
  const lines = [
    `DPK inspect: ${path.basename(dpkPath)}`,
    `manifest: ${identity}`,
    `package: ${identity}`,
    `records: ${decoded.records.length}`,
    `entries: ${archiveEntries.size}`,
  ];
  for (const record of decoded.records) {
    const pathText = depotToRepoRel(record.depotSpec);
    const payloadSummary = describePayloadSizes(record, archiveEntries);
    lines.push(`- ${pathText} action=${record.action} ${payloadSummary}`);
  }
  return lines.join("\n");
}

function formatVerifySummary(dpkPath: string, decoded: { meta: unknown; records: PackRecord[] }, archiveEntries: Map<string, Buffer>): string {
  const identity = describePackageIdentity(decoded.meta);
  return [
    `DPK verify: ${path.basename(dpkPath)}`,
    `manifest: ${identity}`,
    `records: ${decoded.records.length}`,
    `entries: ${archiveEntries.size}`,
    "status: valid",
  ].join("\n");
}

function describePackageIdentity<TUnparsed>(meta: TUnparsed): string {
  const source: JsonObject = Boolean(meta) && isObjectOrNull(meta) && !Array.isArray(meta)
    ? /* SAFETY: asserted as JsonObject. */ meta as JsonObject
    : {};
  for (const candidate of ["package", "packageName", "packageId", "identity", "name", "id"]) {
    const value = source[candidate];
    if (isRuntimeString(value) && value.trim().length > 0) {
      return value;
    }
  }
  return "manifest";
}

function describePayloadSizes(record: PackRecord, archiveEntries: Map<string, Buffer>): string {
  const payloads: string[] = [];
  const names = facetNames(facetStem(record.seqno, record.depotSpec, record.baseRev));
  if (record.ocd.charAt(0) === "o") {
    const size = sizeOf(archiveEntries.get(names.orig));
    payloads.push(`orig=${size} bytes`);
  }
  if (record.ocd.charAt(1) === "c") {
    const size = sizeOf(archiveEntries.get(names.changed));
    payloads.push(`changed=${size} bytes`);
  }
  return payloads.length > 0 ? `payload sizes: ${payloads.join(", ")}` : "payload sizes: none";
}

function sizeOf(entry: Buffer | undefined): number {
  return entry?.length ?? 0;
}

async function loadArchive(dpkPath: string, label: string): Promise<Map<string, Buffer>> {
  if (!fs.existsSync(dpkPath)) {
    throw new SodaError({ sdMessage: `soda: cannot open ${label}: file not found` });
  }
  try {
    const archiveEntries = await readArchive(dpkPath);
    if (!(archiveEntries instanceof Map)) {
      throw new Error("archive did not contain entries");
    }
    return /* SAFETY: asserted as Map<string, Buffer>. */ archiveEntries as Map<string, Buffer>;
  } catch (err) {
    throw new SodaError({ sdMessage: `soda: invalid .dpk archive ${label}: ${String(err)}` });
  }
}

function validateArchivePayloads(records: PackRecord[], archiveEntries: Map<string, Buffer>): void {
  for (const record of records) {
    const names = facetNames(facetStem(record.seqno, record.depotSpec, record.baseRev));
    if (record.ocd.charAt(0) === "o" && !archiveEntries.has(names.orig)) {
      throw new SodaError({ sdMessage: `soda: invalid .dpk archive: missing original payload for ${record.depotSpec}` });
    }
    if (record.ocd.charAt(1) === "c" && !archiveEntries.has(names.changed)) {
      throw new SodaError({ sdMessage: `soda: invalid .dpk archive: missing changed payload for ${record.depotSpec}` });
    }
    if (record.ocd.charAt(2) === "d" && !archiveEntries.has(names.diff)) {
      throw new SodaError({ sdMessage: `soda: invalid .dpk archive: missing diff payload for ${record.depotSpec}` });
    }
  }
}

function buildProvenance(repoRoot: string, workspaceDir: string, wtName: string, journalEventId: string | undefined) {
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
