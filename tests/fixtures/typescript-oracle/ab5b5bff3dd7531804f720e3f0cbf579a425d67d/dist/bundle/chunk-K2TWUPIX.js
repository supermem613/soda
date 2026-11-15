import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  SODA_WRITE_VERSION,
  encodeManifest,
  facetNames,
  facetStem
} from "./chunk-WS73DXWQ.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  ConfigResolver,
  assertNoCarryJournal,
  depotToRepoRel,
  resolveFileType
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  blobForm,
  materializeWithOwnership,
  pal,
  readHeadWorktreeForm,
  readPending
} from "./chunk-EV4QPXXP.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/pack/pending.ts
import path from "node:path";
async function buildPendingArchive(workspaceDir, wtName, repoRoot, cl, opLabel = "pack") {
  const records = [];
  const entries = [];
  assertNoCarryJournal(workspaceDir, wtName, opLabel.startsWith("shelf") ? "saving shelf" : "packing");
  const pending = readPending(workspaceDir, wtName);
  const carried = readConflicts(workspaceDir, wtName).conflicts;
  if (carried.length > 0) {
    const conflictedPaths = new Set(carried.map((c) => c.path));
    const clFiles = pending.changelists[cl]?.files ?? [];
    const blocked = clFiles.map((f) => depotToRepoRel(f.depotPath)).filter((rel) => conflictedPaths.has(rel));
    if (blocked.length > 0) {
      const many = blocked.length > 1;
      throw new SodaError({
        sdMessage: `soda: cannot ${opLabel} change ${cl}; unresolved carried conflict in ${blocked.join(", ")}.`,
        hint: `Edit ${many ? "each file" : "the file"} to remove the <<<<<<< / ======= / >>>>>>> markers, then run 'sd resolve ${blocked[0]}'${many ? " for each path" : ""} to clear it, then re-run ${opLabel}. 'sd conflicts' lists every carried conflict.`
      });
    }
  }
  collectPendingRecords(pending, repoRoot, cl, records, entries);
  if (records.length === 0) {
    return { manifestText: "", entries: [], records: [], pending };
  }
  const changelist = pending.changelists[cl];
  const description = changelist?.description ?? `Pack of changelist ${cl}`;
  const meta = await buildMeta(repoRoot, description, workspaceDir);
  const submitBlock = changelist?.blocks?.find((block) => block.op === "submit");
  if (submitBlock) {
    meta.provenance = {
      ...meta.provenance,
      BlockedOperations: "submit"
    };
    if (submitBlock.reason) {
      meta.provenance.BlockSubmitReason = submitBlock.reason;
    }
  }
  return { manifestText: encodeManifest(meta, records), entries, records, pending };
}
function collectPendingRecords(pending, repoRoot, cl, records, entries) {
  const ch = pending.changelists[cl];
  if (!ch || ch.files.length === 0) {
    return;
  }
  const sorted = [...ch.files].sort((a, b) => a.depotPath.localeCompare(b.depotPath));
  let seq = 0;
  for (const f of sorted) {
    const assignments = pending.chunkOwnership?.[f.depotPath] ?? [];
    pushRecordFromOpenedFile(seq, f, repoRoot, cl, assignments, records, entries);
    seq++;
  }
}
function pushRecordFromOpenedFile(seq, f, repoRoot, cl, assignments, records, entries) {
  const action = toPackAction(f.action);
  const resolvedType = action === "delete" ? f.type : resolveFileType(f.workspacePath);
  const type = resolvedType === "binary" ? "binary" : "text";
  const baseRev = action === "add" ? 0 : 1;
  let ocd;
  switch (action) {
    case "add":
      ocd = "_c_";
      break;
    case "edit":
      ocd = "oc_";
      break;
    case "delete":
      ocd = type === "binary" ? "___" : "o__";
      break;
    default:
      throw new SodaError({ sdMessage: `soda: pack does not support action "${f.action}".` });
  }
  const record = {
    seqno: seq,
    action,
    type,
    ocd,
    depotSpec: f.depotPath,
    baseRev,
    mappedSpec: f.depotPath
  };
  records.push(record);
  const stem = facetStem(seq, f.depotPath, baseRev);
  const names = facetNames(stem);
  if (ocd.charAt(0) === "o") {
    const orig = readHeadBlobBuf(f.workspacePath, repoRoot);
    if (orig === null) {
      throw new SodaError({
        sdMessage: `${f.depotPath} - cannot read HEAD blob for orig facet (file not in HEAD?).`
      });
    }
    entries.push({ name: names.orig, data: orig });
  }
  if (ocd.charAt(1) === "c") {
    if (!fs.existsSync(f.workspacePath)) {
      throw new SodaError({
        sdMessage: `${f.depotPath} - working file is missing; cannot pack changed facet.`
      });
    }
    const synthesized = action === "edit" && type === "text" && assignments.length > 0;
    if (synthesized) {
      const rel = path.relative(repoRoot, f.workspacePath).split(path.sep).join("/");
      const headBytes = readHeadWorktreeForm(repoRoot, rel);
      const worktree = fs.readFileSync(f.workspacePath);
      const changed = headBytes !== null ? blobForm(repoRoot, rel, materializeWithOwnership(headBytes, worktree, assignments, cl, DEFAULT_CL)) : worktree;
      entries.push({ name: names.changed, data: changed });
    } else {
      entries.push({ name: names.changed, sourcePath: f.workspacePath });
    }
  }
}
function toPackAction(a) {
  if (a === "edit" || a === "add" || a === "delete") {
    return a;
  }
  throw new SodaError({ sdMessage: `soda: pack does not support action "${a}".` });
}
function readHeadBlobBuf(absPath, repoRoot) {
  const rel = path.relative(repoRoot, absPath).split(path.sep).join("/");
  const r = pal.objects.showBlob(`HEAD:${rel}`, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout;
}
async function buildMeta(repoRoot, description, workspaceDir) {
  const resolver = new ConfigResolver({ repoRoot, workspaceDir });
  const user = resolver.resolve("user.name")?.value ?? "soda";
  const client = resolver.resolve("pack.client")?.value ?? "SODA-CLIENT";
  return {
    versionRead: SODA_WRITE_VERSION,
    port: "soda:0",
    user,
    client,
    datime: Math.floor(Date.now() / 1e3),
    description
  };
}

export {
  buildPendingArchive,
  buildMeta
};
