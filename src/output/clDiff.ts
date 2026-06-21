import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { git } from "../git/plumbing.js";

export interface ClDiffTarget {
  depotPath: string;
  workspacePath: string;
  action: string;
  baseBlob?: Buffer;
  targetWorkspacePath?: string;
  targetBlob?: Buffer;
  change?: string;
  header?: string;
}

export interface RenderedClDiff {
  depotPath: string;
  action: string;
  change?: string;
  diff: string;
  oldPath: string;
  newPath: string;
  format: "unified";
  additions: number;
  deletions: number;
  display: string;
}

export function renderClDiffTargets(targets: ClDiffTarget[], repoRoot: string): RenderedClDiff[] {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-diff-"));
  try {
    const emptyPath = path.join(tmpDir, "empty");
    fs.writeFileSync(emptyPath, "");
    return targets.map((target, index) => {
      const rawDiff = renderDiffBody(target, index, emptyPath, tmpDir, repoRoot);
      const diff = chunkOnly(rawDiff);
      const counts = countLineChanges(diff);
      const fileHeader = `==== ${target.depotPath}#have - ${target.workspacePath} ====\n`;
      return {
        depotPath: target.depotPath,
        action: target.action,
        change: target.change,
        diff,
        oldPath: target.depotPath,
        newPath: target.depotPath,
        format: "unified",
        additions: counts.additions,
        deletions: counts.deletions,
        display: (target.header ?? "") + fileHeader + rawDiff,
      };
    });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function renderDiffBody(
  target: ClDiffTarget,
  index: number,
  emptyPath: string,
  tmpDir: string,
  repoRoot: string,
): string {
  if (target.action === "add") {
    const targetPath = materializeTarget(target, index, tmpDir);
    return targetPath ? diffNoIndex(emptyPath, targetPath, repoRoot) : "";
  }
  if (target.action === "delete") {
    const basePath = materializeBlob(target.baseBlob, index, "base", tmpDir);
    return basePath ? diffNoIndex(basePath, emptyPath, repoRoot) : "";
  }

  const basePath = materializeBlob(target.baseBlob, index, "base", tmpDir);
  if (!basePath) {
    return `(no have-revision; opened-for-edit without baseline)`;
  }
  const targetPath = materializeTarget(target, index, tmpDir);
  return targetPath ? diffNoIndex(basePath, targetPath, repoRoot) : "";
}

function materializeTarget(target: ClDiffTarget, index: number, tmpDir: string): string | undefined {
  if (target.targetBlob) {
    return materializeBlob(target.targetBlob, index, "target", tmpDir);
  }
  if (target.targetWorkspacePath && fs.existsSync(target.targetWorkspacePath)) {
    return target.targetWorkspacePath;
  }
  return undefined;
}

function materializeBlob(blob: Buffer | undefined, index: number, label: string, tmpDir: string): string | undefined {
  if (!blob) {
    return undefined;
  }
  const blobPath = path.join(tmpDir, `${index}-${label}`);
  fs.writeFileSync(blobPath, blob);
  return blobPath;
}

function diffNoIndex(left: string, right: string, repoRoot: string): string {
  return git(["diff", "--no-index", "--no-color", "--", left, right], { cwd: repoRoot }).stdout;
}

function chunkOnly(diff: string): string {
  const firstChunk = diff.search(/^@@ /m);
  return firstChunk === -1 ? diff : diff.slice(firstChunk);
}

function countLineChanges(diff: string): { additions: number; deletions: number } {
  let additions = 0;
  let deletions = 0;
  for (const line of diff.split(/\r?\n/)) {
    if (line.startsWith("+") && !line.startsWith("+++")) {
      additions += 1;
    } else if (line.startsWith("-") && !line.startsWith("---")) {
      deletions += 1;
    }
  }
  return { additions, deletions };
}
