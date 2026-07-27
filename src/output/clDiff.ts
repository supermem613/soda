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
    const bundleStore = createBundleStore();
    const gitBodies = runPerfSpan(options?.perf, "vdiff:render-targets:batch-diff", () =>
      batchedGitDiffBodies(targets, tmpDir, repoRoot));
    return targets.map((target, index) => {
      const diffSpanName = usesInProcessTextDiff(target) ? "vdiff:render-targets:text-diff" : "vdiff:render-targets:diff-body";
      const rawDiff = runPerfSpan(options?.perf, diffSpanName, () =>
        usesInProcessTextDiff(target) ? inProcessTextDiffBody(target) : gitBodies.get(index) ?? "");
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

const NO_BASELINE_BODY = "(no have-revision; opened-for-edit without baseline)";

function inProcessTextDiffBody(target: ClDiffTarget): string {
  const oldText = target.action === "add" ? "" : target.baseBlob?.toString("utf8") ?? "";
  const newText = target.action === "delete" ? "" : target.targetBlob?.toString("utf8") ?? "";
  return fullContextUnifiedDiff(oldText, newText);
}

/**
 * Materialize every git-diffed target into two sibling directories and read all
 * of their patches from ONE `git diff --no-index`.
 *
 * git compares two directories by matching relative paths, so each target takes
 * its index as its name on both sides. Every target is written to both sides,
 * using an empty file where a side has no content, which is what the per-target
 * form did with a shared empty file. Because no path is ever missing from one
 * side, git never sees an add or delete here and never runs rename detection,
 * so each emitted patch is byte-identical to the per-file invocation it
 * replaces. The subprocess count drops from one per opened file to one.
 *
 * cwd stays repoRoot so repo-local diff configuration resolves exactly as
 * before.
 */
function batchedGitDiffBodies(targets: ClDiffTarget[], tmpDir: string, repoRoot: string): Map<number, string> {
  const bodies = new Map<number, string>();
  const baseDir = path.join(tmpDir, "base");
  const targetDir = path.join(tmpDir, "target");
  fs.mkdirSync(baseDir, { recursive: true });
  fs.mkdirSync(targetDir, { recursive: true });

  let pending = 0;
  targets.forEach((target, index) => {
    if (usesInProcessTextDiff(target)) {
      return;
    }
    const basePath = path.join(baseDir, String(index));
    const targetPath = path.join(targetDir, String(index));
    if (target.action === "delete") {
      if (!target.baseBlob) {
        return;
      }
      fs.writeFileSync(basePath, target.baseBlob);
      fs.writeFileSync(targetPath, "");
    } else if (target.action === "add") {
      // The target side is written first so a target that cannot be
      // materialized leaves neither side behind, which would otherwise read as
      // a one-sided delete.
      if (!materializeTargetInto(target, targetPath)) {
        return;
      }
      fs.writeFileSync(basePath, "");
    } else {
      if (!target.baseBlob) {
        bodies.set(index, NO_BASELINE_BODY);
        return;
      }
      if (!materializeTargetInto(target, targetPath)) {
        return;
      }
      fs.writeFileSync(basePath, target.baseBlob);
    }
    pending += 1;
  });

  if (pending === 0) {
    return bodies;
  }

  const out = git(["diff", "--no-index", "--no-color", "--", baseDir, targetDir], { cwd: repoRoot }).stdout;
  for (const section of out.split(/^diff --git /m)) {
    if (!section) {
      continue;
    }
    const newline = section.indexOf("\n");
    const header = newline === -1 ? section : section.slice(0, newline);
    // Each side is named for its target index, so the trailing number on the
    // header identifies the section however git quoted or escaped the path.
    const match = header.match(/(\d+)"?\s*$/);
    if (!match) {
      continue;
    }
    bodies.set(Number(match[1]), `diff --git ${section}`);
  }
  return bodies;
}

function materializeTargetInto(target: ClDiffTarget, destPath: string): boolean {
  if (target.targetBlob) {
    fs.writeFileSync(destPath, target.targetBlob);
    return true;
  }
  if (target.targetWorkspacePath && fs.existsSync(target.targetWorkspacePath)) {
    fs.copyFileSync(target.targetWorkspacePath, destPath);
    return true;
  }
  return false;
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
