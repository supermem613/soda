import { SodaError } from "../errors.js";
import { git, gitBuf } from "../git/plumbing.js";
import { type PackAction, type PackType } from "../pack/manifest.js";

export interface HistoryDiffItem {
  repoRel: string;
  status: "A" | "M" | "D";
  action: PackAction;
  type: PackType;
  ocd: string;
  baseRev: number;
  oldBlob: Buffer | null;
  newBlob: Buffer | null;
}

export async function enumerateCommittedHistoryItems(
  repoRoot: string,
  baseTree: string,
  tipTree: string,
): Promise<HistoryDiffItem[]> {
  const diff = git(["diff", "-z", "--name-status", "--no-renames", `${baseTree}..${tipTree}`], { cwd: repoRoot });
  if (diff.status !== 0) {
    throw new SodaError({ sdMessage: `soda: diff ${baseTree}..${tipTree} failed: ${diff.stderr.trim()}` });
  }

  const items = parseDiffNameStatusZ(diff.stdout);
  items.sort((a, b) => a.repoRel.localeCompare(b.repoRel));

  const out: HistoryDiffItem[] = [];
  for (const item of items) {
    let action: PackAction;
    let ocd: string;
    let baseRev: number;
    switch (item.status) {
      case "A":
        action = "add";
        ocd = "_c_";
        baseRev = 0;
        break;
      case "M":
        action = "edit";
        ocd = "oc_";
        baseRev = 1;
        break;
      case "D":
        action = "delete";
        baseRev = 1;
        ocd = "o__";
        break;
      default:
        throw new SodaError({ sdMessage: `${item.repoRel} - unsupported diff status "${item.status}".` });
    }

    const newBlob = action === "delete" ? null : await readBlobBuf(repoRoot, tipTree, item.repoRel);
    const oldBlob = action === "add" ? null : await readBlobBuf(repoRoot, baseTree, item.repoRel);
    const probe = newBlob ?? oldBlob ?? Buffer.alloc(0);
    const type: PackType = isBinaryBuf(probe) ? "binary" : "text";
    if (action === "delete" && type === "binary") {
      ocd = "___";
    }

    out.push({
      repoRel: item.repoRel,
      status: item.status,
      action,
      type,
      ocd,
      baseRev,
      oldBlob,
      newBlob,
    });
  }

  return out;
}

interface DiffItem {
  status: "A" | "M" | "D";
  repoRel: string;
}

function parseDiffNameStatusZ(stdout: string): DiffItem[] {
  const out: DiffItem[] = [];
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

async function readBlobBuf(repoRoot: string, treeish: string, repoRel: string): Promise<Buffer | null> {
  const r = gitBuf(["show", `${treeish}:${repoRel}`], { cwd: repoRoot });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout;
}

function isBinaryBuf(buf: Buffer): boolean {
  const probe = buf.subarray(0, Math.min(buf.length, 8192));
  return probe.indexOf(0) >= 0;
}
