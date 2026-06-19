import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readPending } from "../sidecar/pending.js";
import { git, gitBuf, resolveCommit } from "../git/plumbing.js";
import { DEFAULT_CL } from "../domain/types.js";
import { detectFileType } from "../domain/fileType.js";
import {
  encodeManifest,
  facetNames,
  facetStem,
  SODA_WRITE_VERSION,
  type PackMeta,
  type PackRecord,
  type PackAction,
  type PackType,
} from "../pack/manifest.js";
import { writeArchive, type DpkEntry } from "../pack/zip.js";
import type { OpenAction, OpenedFile, SdGlobalOpts } from "../domain/types.js";
import { depotToWorkspace } from "../domain/depotPath.js";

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
  return async (cl: string | undefined, cmdOpts: { o?: string }) => {
    return runCommand("pack", globals, async (ctx) => {
      if (!cl) {
        throw new SodaError({ sdMessage: "Usage: pack <change> [-o <file.dpk>]" });
      }

      // A pending CL name (default or clonePrefix.seq) wins over rev parsing;
      // those names are never valid git revs so the namespaces are disjoint.
      // Anything else is resolved as a git commit. The canonical change id we
      // print and name the archive with is the full sha for submitted CLs.
      const pending = readPending(ctx.repoId, ctx.wtName);
      const isPending = cl === DEFAULT_CL || !!pending.changelists[cl];
      const submittedSha = isPending ? null : resolveCommit(cl, ctx.repoRoot);
      if (!isPending && !submittedSha) {
        throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
      }
      const changeId = submittedSha ?? cl;
      const outFile = path.resolve(process.cwd(), cmdOpts.o ?? `${changeId}.dpk`);

      const records: PackRecord[] = [];
      const entries: DpkEntry[] = [];

      if (submittedSha) {
        await collectSubmittedRecords(submittedSha, ctx.repoRoot, records, entries);
      } else {
        collectPendingRecords(ctx.repoId, ctx.wtName, ctx.repoRoot, cl, records, entries);
      }

      if (records.length === 0) {
        throw new SodaError({ sdMessage: `soda: changelist ${changeId} has no files; nothing to pack.` });
      }

      const description = await loadDescription(ctx.repoId, ctx.wtName, cl, submittedSha, ctx.repoRoot);
      const meta = await buildMeta(ctx.repoRoot, description);

      const manifestText = encodeManifest(meta, records);
      const manifestEntry: DpkEntry = { name: "_MANIFEST", data: Buffer.from(manifestText, "utf8") };

      await writeArchive(outFile, [manifestEntry, ...entries]);

      const rs = new ResultSet("pack");
      const lines: string[] = [`Packed change ${changeId} with ${records.length} file(s) to ${outFile}.`];
      for (const r of records) {
        lines.push(`${r.depotSpec}#${r.baseRev} - ${r.action}`);
      }
      rs.addRecord(
        [
          { tag: "cl", value: changeId },
          { tag: "file", value: outFile },
          { tag: "fileCount", value: records.length },
          ...records.map((r) => ({ tag: "path" as const, value: depotToRepoRel(r.depotSpec) })),
        ],
        lines.join("\n"),
      );
      return rs;
    });
  };
}

function collectPendingRecords(
  repoId: string,
  wtName: string,
  repoRoot: string,
  cl: string,
  records: PackRecord[],
  entries: DpkEntry[],
): void {
  const pending = readPending(repoId, wtName);
  const ch = pending.changelists[cl];
  if (!ch || ch.files.length === 0) {
    return;
  }
  // Pack in lexicographic depot order so the output is deterministic
  // and round-trip tests can assert byte equality.
  const sorted = [...ch.files].sort((a, b) => a.depotPath.localeCompare(b.depotPath));
  let seq = 0;
  for (const f of sorted) {
    pushRecordFromOpenedFile(seq, f, repoRoot, records, entries);
    seq++;
  }
}

function pushRecordFromOpenedFile(
  seq: number,
  f: OpenedFile,
  repoRoot: string,
  records: PackRecord[],
  entries: DpkEntry[],
): void {
  const action = toPackAction(f.action);
  const type = f.type === "binary" ? "binary" : "text";
  const baseRev = action === "add" ? 0 : 1;

  let ocd: string;
  switch (action) {
    case "add": ocd = "_c_"; break;
    case "edit": ocd = "oc_"; break;
    case "delete": ocd = type === "binary" ? "___" : "o__"; break;
    default:
      throw new SodaError({ sdMessage: `soda: pack does not support action "${f.action}".` });
  }

  const record: PackRecord = {
    seqno: seq,
    action,
    type,
    ocd,
    depotSpec: f.depotPath,
    baseRev,
    mappedSpec: f.depotPath,
  };
  records.push(record);

  const stem = facetStem(seq, f.depotPath, baseRev);
  const names = facetNames(stem);

  // For pending CL the orig blob is what HEAD currently has on disk
  // for this path. For non-delete, the changed blob is the current
  // working tree bytes. Read both raw so we never normalize encodings.
  if (ocd.charAt(0) === "o") {
    const orig = readHeadBlobBuf(f.workspacePath, repoRoot);
    if (orig === null) {
      throw new SodaError({
        sdMessage: `${f.depotPath} - cannot read HEAD blob for orig facet (file not in HEAD?).`,
      });
    }
    entries.push({ name: names.orig, data: orig });
  }
  if (ocd.charAt(1) === "c") {
    if (!fs.existsSync(f.workspacePath)) {
      throw new SodaError({
        sdMessage: `${f.depotPath} - working file is missing; cannot pack changed facet.`,
      });
    }
    const changed = fs.readFileSync(f.workspacePath);
    entries.push({ name: names.changed, data: changed });
  }
}

async function collectSubmittedRecords(
  sha: string,
  repoRoot: string,
  records: PackRecord[],
  entries: DpkEntry[],
): Promise<void> {
  // git diff --name-status --no-renames sha^..sha gives one A/M/D line per
  // affected path. -z splits NUL so paths with spaces survive.
  const parents = git(["rev-list", "--parents", "-n", "1", sha], { cwd: repoRoot });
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

  const diff = git(["diff", "-z", "--name-status", "--no-renames", `${parent}..${sha}`], { cwd: repoRoot });
  if (diff.status !== 0) {
    throw new SodaError({ sdMessage: `soda: diff ${parent}..${sha} failed: ${diff.stderr.trim()}` });
  }
  const items = parseDiffNameStatusZ(diff.stdout);
  // Lexicographic order keeps the output deterministic across runs.
  items.sort((a, b) => a.repoRel.localeCompare(b.repoRel));

  let seq = 0;
  for (const it of items) {
    const depot = `//depot/${it.repoRel}`;
    let action: PackAction;
    let ocd: string;
    let baseRev: number;
    switch (it.status) {
      case "A": action = "add"; ocd = "_c_"; baseRev = 0; break;
      case "M": action = "edit"; ocd = "oc_"; baseRev = 1; break;
      case "D": action = "delete"; baseRev = 1;
        // Type from parent blob; if missing fall back to text.
        ocd = "o__";
        break;
      default:
        throw new SodaError({ sdMessage: `${depot} - unsupported diff status "${it.status}".` });
    }
    // Type detection uses the parent blob for delete/edit, the new
    // blob for add. Read once and reuse.
    const newBlob = action === "delete" ? null : await readBlobBuf(repoRoot, sha, it.repoRel);
    const oldBlob = action === "add" ? null : await readBlobBuf(repoRoot, parent, it.repoRel);
    const probe = newBlob ?? oldBlob ?? Buffer.alloc(0);
    const type: PackType = isBinaryBuf(probe) ? "binary" : "text";
    if (action === "delete" && type === "binary") {
      ocd = "___";
    }

    const record: PackRecord = {
      seqno: seq,
      action,
      type,
      ocd,
      depotSpec: depot,
      baseRev,
      mappedSpec: depot,
    };
    records.push(record);

    const stem = facetStem(seq, depot, baseRev);
    const names = facetNames(stem);

    if (ocd.charAt(0) === "o" && oldBlob !== null) {
      entries.push({ name: names.orig, data: oldBlob });
    }
    if (ocd.charAt(1) === "c" && newBlob !== null) {
      entries.push({ name: names.changed, data: newBlob });
    }
    seq++;
  }
}

interface DiffItem {
  status: "A" | "M" | "D";
  repoRel: string;
}

function parseDiffNameStatusZ(stdout: string): DiffItem[] {
  const out: DiffItem[] = [];
  // Format: <status>\0<path>\0<status>\0<path>\0...
  const tokens = stdout.split("\0");
  for (let i = 0; i + 1 < tokens.length; i += 2) {
    const status = tokens[i];
    const repoRel = tokens[i + 1];
    if (status === "A" || status === "M" || status === "D") {
      out.push({ status, repoRel });
    }
  }
  return out;
}

function toPackAction(a: OpenAction): PackAction {
  if (a === "edit" || a === "add" || a === "delete") {
    return a;
  }
  throw new SodaError({ sdMessage: `soda: pack does not support action "${a}".` });
}

function readHeadBlobBuf(absPath: string, repoRoot: string): Buffer | null {
  const rel = path.relative(repoRoot, absPath).split(path.sep).join("/");
  const r = gitBuf(["show", `HEAD:${rel}`], { cwd: repoRoot });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout;
}

async function readBlobBuf(repoRoot: string, sha: string, repoRel: string): Promise<Buffer | null> {
  const r = gitBuf(["show", `${sha}:${repoRel}`], { cwd: repoRoot });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout;
}

async function loadDescription(
  repoId: string,
  wtName: string,
  cl: string,
  submittedSha: string | null,
  repoRoot: string,
): Promise<string> {
  if (submittedSha) {
    const r = git(["log", "-1", "--format=%B", submittedSha], { cwd: repoRoot });
    return r.status === 0 ? r.stdout.replace(/\n+$/, "") : "";
  }
  const pending = readPending(repoId, wtName);
  return pending.changelists[cl]?.description ?? `Pack of changelist ${cl}`;
}

async function buildMeta(repoRoot: string, description: string): Promise<PackMeta> {
  const user = readGitConfig(repoRoot, "user.name") || "soda";
  const client = readGitConfig(repoRoot, "soda.client") || "SODA-CLIENT";
  return {
    versionRead: SODA_WRITE_VERSION,
    port: "soda:0",
    user,
    client,
    datime: Math.floor(Date.now() / 1000),
    description,
  };
}

function readGitConfig(repoRoot: string, key: string): string {
  const r = git(["config", "--get", key], { cwd: repoRoot });
  if (r.status !== 0) {
    return "";
  }
  return r.stdout.trim();
}

function isBinaryBuf(buf: Buffer): boolean {
  // Same heuristic as edit.detectFileType for buffers we already have
  // in memory. Detect NUL byte in first 8KB; that catches all the
  // executable / image / archive cases we encounter in practice.
  const probe = buf.subarray(0, Math.min(buf.length, 8192));
  return probe.indexOf(0) >= 0;
}

// Re-exported only so the test harness can use the same path-mapping
// helper apply uses. detectFileType remains the on-disk variant.
export { depotToWorkspace, detectFileType };
