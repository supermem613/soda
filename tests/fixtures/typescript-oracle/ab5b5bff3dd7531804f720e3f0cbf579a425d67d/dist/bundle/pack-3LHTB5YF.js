import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  buildMeta,
  buildPendingArchive
} from "./chunk-K2TWUPIX.js";
import {
  resolvePendingClOperand
} from "./chunk-UI4THKP5.js";
import {
  enumerateCommittedHistoryItems,
  transformDiffBundleToDpk
} from "./chunk-D3WOKZV2.js";
import {
  decodeManifest,
  encodeManifest,
  facetNames,
  facetStem
} from "./chunk-WS73DXWQ.js";
import {
  readArchive,
  writeArchive
} from "./chunk-QCC7B5UR.js";
import {
  invocationWorkingDir,
  resolveFilesystemArtifactPath
} from "./chunk-ANZCHQB5.js";
import "./chunk-M3UCV6DB.js";
import "./chunk-LALMPOE7.js";
import {
  depotToRepoRel,
  depotToWorkspace,
  detectFileType,
  runCommand,
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  DEFAULT_STREAM,
  currentStream,
  pal,
  readPending,
  readStreams,
  withLock
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/pack.ts
import path from "node:path";
function registerPack(globals) {
  return async (cl, cmdOpts) => {
    const inspectFile = isRuntimeString(cmdOpts.inspect) ? cmdOpts.inspect : void 0;
    const verifyFile = isRuntimeString(cmdOpts.verify) ? cmdOpts.verify : void 0;
    const inspectMode = inspectFile !== void 0;
    const verifyMode = verifyFile !== void 0;
    const modeCount = Number(inspectMode) + Number(verifyMode);
    if (inspectMode || verifyMode) {
      return runReadCommand("pack", globals, async () => {
        const fromDiff = isRuntimeString(cmdOpts.fromDiff) ? cmdOpts.fromDiff : isRuntimeString(cmdOpts["from-diff"]) ? cmdOpts["from-diff"] : void 0;
        const workingDir = invocationWorkingDir(globals);
        if (modeCount > 1) {
          throw new SodaError({ sdMessage: "Usage: pack -i <file.dpk> | pack -v <file.dpk>" });
        }
        if (cl || cmdOpts.o || fromDiff) {
          throw new SodaError({ sdMessage: "Usage: pack -i <file.dpk> | pack -v <file.dpk>" });
        }
        return await inspectOrVerifyPack(workingDir, inspectFile, verifyFile);
      });
    }
    return runCommand("pack", globals, async (ctx) => {
      const fromDiff = isRuntimeString(cmdOpts.fromDiff) ? cmdOpts.fromDiff : isRuntimeString(cmdOpts["from-diff"]) ? cmdOpts["from-diff"] : void 0;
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
        const outFile2 = resolveFilesystemArtifactPath(workingDir, cmdOpts.o ?? `${path.basename(bundlePath, path.extname(bundlePath))}.dpk`);
        const meta = await buildMeta(ctx.repoRoot, transform.description ?? `Pack of canonical diff bundle ${path.basename(bundlePath)}`, ctx.workspaceDir);
        const manifestText2 = encodeManifest(meta, transform.records);
        const manifestEntry = { name: "_MANIFEST", data: Buffer.from(manifestText2, "utf8") };
        await writeArchive(outFile2, [manifestEntry, ...transform.entries]);
        return new StructuredResult("pack", [
          {
            cl: path.basename(bundlePath, path.extname(bundlePath)),
            file: outFile2,
            fileCount: transform.records.length,
            paths: transform.records.map((r) => depotToRepoRel(r.depotSpec))
          }
        ]);
      }
      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      let changeOperand = isRuntimeString(cl) ? cl.trim() : "";
      let inferred = false;
      if (!changeOperand) {
        const resolved = resolvePendingClOperand(void 0, pending, { commandHint: "sd pack" });
        changeOperand = resolved.cl;
        inferred = resolved.inferred;
      }
      const isPending = changeOperand === DEFAULT_CL || !!pending.changelists[changeOperand];
      const submittedSha = isPending ? null : pal.history.resolveCommit(changeOperand, ctx.repoRoot);
      if (!isPending && !submittedSha) {
        throw new SodaError({ sdMessage: `Change ${changeOperand} unknown.` });
      }
      const changeId = submittedSha ?? changeOperand;
      const outFile = resolveFilesystemArtifactPath(workingDir, cmdOpts.o ?? `${changeId}.dpk`);
      const records = [];
      const entries = [];
      let manifestText;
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
          const built = await buildPendingArchive(ctx.workspaceDir, ctx.wtName, ctx.repoRoot, changeOperand);
          if (built.records.length === 0) {
            throw new SodaError({ sdMessage: `soda: changelist ${changeId} has no files; nothing to pack.` });
          }
          records.push(...built.records);
          entries.push(...built.entries);
          const meta = await buildMeta(
            ctx.repoRoot,
            pending.changelists[changeOperand]?.description ?? `Pack of changelist ${changeOperand}`,
            ctx.workspaceDir
          );
          meta.provenance = buildProvenance(ctx.repoRoot, ctx.workspaceDir, ctx.wtName, ctx.globals.journalEventId);
          manifestText = encodeManifest(meta, built.records);
        }
        const manifestEntry = { name: "_MANIFEST", data: Buffer.from(manifestText, "utf8") };
        await writeArchive(outFile, [manifestEntry, ...entries]);
      });
      return new StructuredResult("pack", [
        {
          cl: changeId,
          file: outFile,
          fileCount: records.length,
          paths: records.map((r) => depotToRepoRel(r.depotSpec)),
          inferred
        }
      ]);
    });
  };
}
async function inspectOrVerifyPack(workingDir, inspectFile, verifyFile) {
  const inspectMode = inspectFile !== void 0;
  const target = resolveFilesystemArtifactPath(workingDir, inspectFile ?? verifyFile ?? "");
  if (!fs.existsSync(target)) {
    throw new SodaError({ sdMessage: `soda: cannot open ${inspectFile ?? verifyFile}: file not found` });
  }
  const archiveEntries = await loadArchive(target, inspectFile ?? verifyFile ?? "");
  const manifestText = archiveEntries.get("_MANIFEST");
  if (!manifestText) {
    throw new SodaError({ sdMessage: `soda: invalid .dpk archive ${inspectFile ?? verifyFile}: missing _MANIFEST` });
  }
  let decoded;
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
    summary
  }]);
}
function formatInspectSummary(dpkPath, decoded, archiveEntries) {
  const identity = describePackageIdentity(decoded.meta);
  const lines = [
    `DPK inspect: ${path.basename(dpkPath)}`,
    `manifest: ${identity}`,
    `package: ${identity}`,
    `records: ${decoded.records.length}`,
    `entries: ${archiveEntries.size}`
  ];
  for (const record of decoded.records) {
    const pathText = depotToRepoRel(record.depotSpec);
    const payloadSummary = describePayloadSizes(record, archiveEntries);
    lines.push(`- ${pathText} action=${record.action} ${payloadSummary}`);
  }
  return lines.join("\n");
}
function formatVerifySummary(dpkPath, decoded, archiveEntries) {
  const identity = describePackageIdentity(decoded.meta);
  return [
    `DPK verify: ${path.basename(dpkPath)}`,
    `manifest: ${identity}`,
    `records: ${decoded.records.length}`,
    `entries: ${archiveEntries.size}`,
    "status: valid"
  ].join("\n");
}
function describePackageIdentity(meta) {
  const source = Boolean(meta) && isObjectOrNull(meta) && !Array.isArray(meta) ? (
    /* SAFETY: asserted as JsonObject. */
    meta
  ) : {};
  for (const candidate of ["package", "packageName", "packageId", "identity", "name", "id"]) {
    const value = source[candidate];
    if (isRuntimeString(value) && value.trim().length > 0) {
      return value;
    }
  }
  return "manifest";
}
function describePayloadSizes(record, archiveEntries) {
  const payloads = [];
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
function sizeOf(entry) {
  return entry?.length ?? 0;
}
async function loadArchive(dpkPath, label) {
  if (!fs.existsSync(dpkPath)) {
    throw new SodaError({ sdMessage: `soda: cannot open ${label}: file not found` });
  }
  try {
    const archiveEntries = await readArchive(dpkPath);
    if (!(archiveEntries instanceof Map)) {
      throw new Error("archive did not contain entries");
    }
    return (
      /* SAFETY: asserted as Map<string, Buffer>. */
      archiveEntries
    );
  } catch (err) {
    throw new SodaError({ sdMessage: `soda: invalid .dpk archive ${label}: ${String(err)}` });
  }
}
function validateArchivePayloads(records, archiveEntries) {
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
function buildProvenance(repoRoot, workspaceDir, wtName, journalEventId) {
  const head = readHeadDirect(repoRoot);
  const stream = currentStream(readStreams(workspaceDir), wtName);
  return {
    sourceRepoRoot: repoRoot,
    sourceWorktree: wtName,
    sourceStream: stream,
    sourceSidequest: stream === DEFAULT_STREAM ? "" : stream,
    sourceHead: head.sha ?? "",
    sourceRef: head.ref ?? "",
    journalEventId: journalEventId ?? ""
  };
}
async function collectSubmittedRecords(sha, repoRoot, records, entries) {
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
    const record = {
      seqno: seq,
      action: it.action,
      type: it.type,
      ocd: it.ocd,
      depotSpec: depot,
      baseRev: it.baseRev,
      mappedSpec: depot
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
async function loadSubmittedDescription(submittedSha, repoRoot) {
  const r = pal.commit.logFormat(["-1", "--format=%B", submittedSha], repoRoot);
  return r.status === 0 ? r.stdout.replace(/\n+$/, "") : "";
}
export {
  depotToWorkspace,
  detectFileType,
  registerPack
};
