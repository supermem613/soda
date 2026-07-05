import { fs } from "../platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { git } from "../git/plumbing.js";
import type { SdDiffContentReference, SdDiffContext, SdDiffSourceMetadata } from "../domain/types.js";
import { buildContentReference, createBundleStore, toTextContent, toFullText, type DiffBundleStore } from "../diff/bundleStore.js";
import type { PerfRecorder } from "../platform/perf.js";
import { fullContextUnifiedDiff } from "../vdiff/expandDiff.js";

export interface ClDiffTarget {
  depotPath: string;
  workspacePath: string;
  action: string;
  type?: string;
  haveRev?: string;
  baseBlob?: Buffer;
  targetWorkspacePath?: string;
  targetBlob?: Buffer;
  change?: string;
  header?: string;
  readOnly?: boolean;
}

export interface RenderedClDiff {
  depotPath: string;
  action: string;
  type?: string;
  change?: string;
  diff: string;
  oldPath: string;
  newPath: string;
  format: "unified";
  additions: number;
  deletions: number;
  display: string;
  ocd?: string;
  depotSpec?: string;
  baseRev?: number | null;
  mappedSpec?: string;
  orig?: SdDiffContentReference | null;
  changed?: SdDiffContentReference | null;
  oldContent?: string | null;
  newContent?: string | null;
  source?: SdDiffSourceMetadata;
  readOnly?: boolean;
  context?: SdDiffContext;
  bundleStore?: DiffBundleStore;
}

export interface RenderClDiffOptions {
  // Inline each side's full text regardless of size, instead of dropping content
  // above the bundle inline cap. The vdiff visual surface needs whole files so it
  // can render complete context; sd diff keeps the bounded default.
  fullText?: boolean;
  perf?: PerfRecorder;
}

export function renderClDiffTargets(targets: ClDiffTarget[], repoRoot: string, options?: RenderClDiffOptions): RenderedClDiff[] {
  const inlineText = options?.fullText ? toFullText : toTextContent;
  const tmpDir = runPerfSpan(options?.perf, "vdiff:render-targets:setup", () => fs.mkdtempSync(path.join(os.tmpdir(), "soda-diff-")));
  try {
    const emptyPath = path.join(tmpDir, "empty");
    const bundleStore = createBundleStore();
    fs.writeFileSync(emptyPath, "");
    return targets.map((target, index) => {
      const diffSpanName = usesInProcessTextDiff(target) ? "vdiff:render-targets:text-diff" : "vdiff:render-targets:diff-body";
      const rawDiff = runPerfSpan(options?.perf, diffSpanName, () => renderDiffBody(target, index, emptyPath, tmpDir, repoRoot));
      const diff = runPerfSpan(options?.perf, "vdiff:render-targets:chunk-only", () => chunkOnly(rawDiff));
      const counts = runPerfSpan(options?.perf, "vdiff:render-targets:count-lines", () => countLineChanges(diff));
      const fileHeader = `==== ${target.depotPath}#have - ${target.workspacePath} ====\n`;
      const { orig, changed, oldContent, newContent } = runPerfSpan(options?.perf, "vdiff:render-targets:content-fields", () => {
        const baseBytes = target.action === "delete" || target.action === "edit" ? target.baseBlob : undefined;
        const targetBytes = target.action === "add" || target.action === "edit"
          ? (target.targetBlob ?? (target.targetWorkspacePath && fs.existsSync(target.targetWorkspacePath) ? fs.readFileSync(target.targetWorkspacePath) : undefined))
          : undefined;
        return {
          baseBytes,
          targetBytes,
          orig: buildContentReference(baseBytes, target.depotPath, target.action === "delete" ? target.workspacePath : target.depotPath, bundleStore),
          changed: buildContentReference(targetBytes, target.depotPath, target.workspacePath, bundleStore),
          oldContent: inlineText(baseBytes),
          newContent: inlineText(targetBytes),
        };
      });
      return {
        depotPath: target.depotPath,
        action: target.action,
        type: target.type,
        change: target.change,
        diff,
        oldPath: target.depotPath,
        newPath: target.depotPath,
        format: "unified",
        additions: counts.additions,
        deletions: counts.deletions,
        display: (target.header ?? "") + fileHeader + rawDiff,
        ocd: target.change ?? "",
        depotSpec: target.depotPath,
        baseRev: null,
        mappedSpec: target.workspacePath,
        orig,
        changed,
        oldContent,
        newContent,
        source: {
          kind: "sd-diff",
          formatVersion: 1,
          origin: target.change ?? "pending",
          producedAt: new Date().toISOString(),
        },
        readOnly: target.readOnly ?? false,
        context: {
          recordIndex: index,
          pendingCl: target.change,
          workspacePath: target.workspacePath,
          depotPath: target.depotPath,
          action: target.action,
          type: target.type,
        },
        bundleStore,
      };
    });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }

  function runPerfSpan<T>(perf: PerfRecorder | undefined, name: string, fn: () => T): T {
    if (!perf) {
      return fn();
    }
    perf.startSpan(name);
    try {
      return fn();
    } finally {
      perf.endSpan(name);
    }
  }
}

function usesInProcessTextDiff(target: ClDiffTarget): boolean {
  if (target.readOnly !== true) {
    return false;
  }
  if (target.action === "edit") {
    return isTextBlob(target.baseBlob) && isTextBlob(target.targetBlob);
  }
  if (target.action === "add") {
    return isTextBlob(target.targetBlob);
  }
  if (target.action === "delete") {
    return isTextBlob(target.baseBlob);
  }
  return false;
}

function isTextBlob(blob: Buffer | undefined): blob is Buffer {
  return !!blob && !blob.includes(0);
}

function renderDiffBody(
  target: ClDiffTarget,
  index: number,
  emptyPath: string,
  tmpDir: string,
  repoRoot: string,
): string {
  if (usesInProcessTextDiff(target)) {
    const oldText = target.action === "add" ? "" : target.baseBlob?.toString("utf8") ?? "";
    const newText = target.action === "delete" ? "" : target.targetBlob?.toString("utf8") ?? "";
    return fullContextUnifiedDiff(oldText, newText);
  }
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
