import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { readBlobsAtBatch } from "../git/plumbing.js";
import { type PackAction, type PackType } from "../pack/manifest.js";
import type { PerfRecorder } from "../platform/perf.js";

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

export interface HistoryDiffManifestItem {
  repoRel: string;
  status: "A" | "M" | "D";
  action: PackAction;
  type: PackType;
}

export async function enumerateCommittedHistoryManifestItems(
  repoRoot: string,
  baseTree: string,
  tipTree: string,
  perf?: PerfRecorder,
): Promise<HistoryDiffManifestItem[]> {
  const items = await readNameStatusItems(repoRoot, baseTree, tipTree, perf);
  return items.map((item) => ({
    repoRel: item.repoRel,
    status: item.status,
    action: actionForStatus(item.status),
    type: "text",
  }));
}

export async function readBatchedBlobContents(
  repoRoot: string,
  treeish: string,
  paths: string[],
): Promise<Map<string, Buffer | null>> {
  return readBlobsAtBatch(treeish, paths, repoRoot);
}

export async function enumerateCommittedHistoryItems(
  repoRoot: string,
  baseTree: string,
  tipTree: string,
  perf?: PerfRecorder,
): Promise<HistoryDiffItem[]> {
  const items = await readNameStatusItems(repoRoot, baseTree, tipTree, perf);

  const oldPaths: string[] = [];
  const newPaths: string[] = [];
  for (const item of items) {
    if (item.status !== "A") {
      oldPaths.push(item.repoRel);
    }
    if (item.status !== "D") {
      newPaths.push(item.repoRel);
    }
  }

  const oldBlobsByPath = await runPerfSpanAsync(perf, "vdiff:history:read-old-blobs", async () =>
    readBatchedBlobContents(repoRoot, baseTree, oldPaths),
  );
  const newBlobsByPath = await runPerfSpanAsync(perf, "vdiff:history:read-new-blobs", async () =>
    readBatchedBlobContents(repoRoot, tipTree, newPaths),
  );

  return runPerfSpanAsync(perf, "vdiff:history:build-items", async () => {
    const out: HistoryDiffItem[] = [];
    for (const item of items) {
      let ocd: string;
      let baseRev: number;
      const action = actionForStatus(item.status);
      switch (item.status) {
        case "A":
          ocd = "_c_";
          baseRev = 0;
          break;
        case "M":
          ocd = "oc_";
          baseRev = 1;
          break;
        case "D":
          baseRev = 1;
          ocd = "o__";
          break;
        default:
          throw new SodaError({ sdMessage: `${item.repoRel} - unsupported diff status "${item.status}".` });
      }

      const newBlob = action === "delete" ? null : newBlobsByPath.get(item.repoRel) ?? null;
      const oldBlob = action === "add" ? null : oldBlobsByPath.get(item.repoRel) ?? null;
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
  });
}

interface DiffItem {
  status: "A" | "M" | "D";
  repoRel: string;
}

async function readNameStatusItems(
  repoRoot: string,
  baseTree: string,
  tipTree: string,
  perf?: PerfRecorder,
): Promise<DiffItem[]> {
  return runPerfSpanAsync(perf, "vdiff:history:name-status", async () => {
    const diff = pal.diff.nameStatusZBetween(baseTree, tipTree, repoRoot);
    if (diff.status !== 0) {
      throw new SodaError({ sdMessage: `soda: diff ${baseTree} ${tipTree} failed: ${diff.stderr.trim()}` });
    }

    const items = parseDiffNameStatusZ(diff.stdout);
    items.sort((a, b) => a.repoRel.localeCompare(b.repoRel));
    return items;
  });
}

function actionForStatus(status: "A" | "M" | "D"): PackAction {
  switch (status) {
    case "A":
      return "add";
    case "M":
      return "edit";
    case "D":
      return "delete";
  }
}

async function runPerfSpanAsync<T>(perf: PerfRecorder | undefined, name: string, callback: () => Promise<T>): Promise<T> {
  if (!perf) {
    return callback();
  }
  perf.startSpan(name);
  try {
    return await callback();
  } finally {
    perf.endSpan(name);
  }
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

function isBinaryBuf(buf: Buffer): boolean {
  const probe = buf.subarray(0, Math.min(buf.length, 8192));
  return probe.indexOf(0) >= 0;
}
