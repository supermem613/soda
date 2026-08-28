import { fs } from "../platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { randomBytes } from "node:crypto";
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
  // Visual surfaces require a full-context patch body. Ordinary sd diff must
  // use git so repository attributes can select diff drivers.
  inProcessFullContext?: boolean;
  perf?: PerfRecorder;
}

export function renderClDiffTargets(targets: ClDiffTarget[], repoRoot: string, options?: RenderClDiffOptions): RenderedClDiff[] {
  const inlineText = options?.fullText ? toFullText : toTextContent;
  const useInProcessTextDiff = options?.inProcessFullContext === true;
  const tmpDir = runPerfSpan(options?.perf, "vdiff:render-targets:setup", () => fs.mkdtempSync(path.join(os.tmpdir(), "soda-diff-")));
  try {
    const bundleStore = createBundleStore();
    const gitBodies = runPerfSpan(options?.perf, "vdiff:render-targets:batch-diff", () =>
      batchedGitDiffBodies(targets, tmpDir, repoRoot, useInProcessTextDiff));
    return targets.map((target, index) => {
      const diffSpanName = usesInProcessTextDiff(target, useInProcessTextDiff) ? "vdiff:render-targets:text-diff" : "vdiff:render-targets:diff-body";
      const rawDiff = runPerfSpan(options?.perf, diffSpanName, () =>
        usesInProcessTextDiff(target, useInProcessTextDiff) ? inProcessTextDiffBody(target) : gitBodies.get(index) ?? "");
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

function usesInProcessTextDiff(target: ClDiffTarget, enabled: boolean): boolean {
  if (!enabled || target.readOnly !== true) {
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
 * Materialize every git-diffed target into two sibling directory trees and read
 * their patches from as few `git diff --no-index` invocations as the size
 * budget allows.
 *
 * Layout matters for correctness, not just tidiness. git resolves diff
 * attributes from the filespec it is handed, so a copy has to carry the path
 * the `.gitattributes` patterns expect. Materializing under a bare index
 * silently drops every name-driven attribute: a `diff=<driver>` funcname
 * heading falls back to git's default rule and a `-diff` path renders as text
 * instead of binary. Each side therefore keeps the target's repo-relative path
 * beneath a per-target index directory.
 *
 * Every target is written to BOTH sides, using an empty file where a side has
 * no content, which is what the per-target form did with a shared empty file.
 * No path is ever one-sided, so git never emits an add or delete here and never
 * runs rename detection.
 *
 * cwd stays repoRoot so repo-local diff configuration resolves exactly as
 * before.
 */
function batchedGitDiffBodies(targets: ClDiffTarget[], tmpDir: string, repoRoot: string, useInProcessTextDiff: boolean): Map<number, string> {
  const bodies = new Map<number, string>();
  const prepared: PreparedTarget[] = [];

  targets.forEach((target, index) => {
    if (usesInProcessTextDiff(target, useInProcessTextDiff)) {
      return;
    }
    if (target.action !== "delete" && target.action !== "add" && !target.baseBlob) {
      bodies.set(index, NO_BASELINE_BODY);
      return;
    }
    const source = targetSourceFor(target);
    if (target.action !== "delete" && source === undefined) {
      return;
    }
    if (target.action === "delete" && !target.baseBlob) {
      return;
    }
    const baseBytes = target.action === "add" ? 0 : target.baseBlob?.length ?? 0;
    const targetBytes = target.action === "delete" ? 0 : sourceSize(source);
    prepared.push({ index, target, source, name: materializedName(target, repoRoot, index), weight: baseBytes + targetBytes });
  });

  if (prepared.length === 0) {
    return bodies;
  }

  for (const [groupIndex, group] of chunkByWeight(prepared, BATCH_CONTENT_BUDGET_BYTES).entries()) {
    runDiffGroup(group, groupIndex, bodies, tmpDir, repoRoot);
  }
  return bodies;
}

/**
 * An ASCII marker placed in the scratch directory names.
 *
 * Section attribution reads the index out of the path git printed, so the part
 * of that path it anchors on must survive git's quoting. git C-escapes any byte
 * outside ASCII, and it escapes the WHOLE path when any component needs it, so
 * anchoring on the absolute scratch path breaks on a machine whose temp
 * directory contains a non-ASCII character. Every such batch would quietly take
 * the per-file fallback and give up the whole point of batching. The marker is
 * generated per process, is always ASCII, and sits after the temp root, so
 * git never escapes it.
 */
const SCRATCH_MARKER = `sd${randomBytes(5).toString("hex")}`;

interface PreparedTarget {
  index: number;
  target: ClDiffTarget;
  source: TargetSource | undefined;
  name: string;
  weight: number;
}

type TargetSource = { kind: "blob"; blob: Buffer } | { kind: "path"; path: string };

/**
 * Content bytes allowed through one `git diff --no-index`. The batched call
 * inherits the same stdout cap the per-file call had, but now carries every
 * file's patch at once, so a wide changelist could overflow a limit that the
 * per-file form never approached. Grouping keeps each invocation's output in
 * the same range a handful of files always produced. A single target heavier
 * than the budget still runs alone, which is exactly what it did before.
 */
const BATCH_CONTENT_BUDGET_BYTES = 64 * 1024 * 1024;

function chunkByWeight(items: PreparedTarget[], budget: number): PreparedTarget[][] {
  const groups: PreparedTarget[][] = [];
  let current: PreparedTarget[] = [];
  let total = 0;
  for (const item of items) {
    if (current.length > 0 && total + item.weight > budget) {
      groups.push(current);
      current = [];
      total = 0;
    }
    current.push(item);
    total += item.weight;
  }
  if (current.length > 0) {
    groups.push(current);
  }
  return groups;
}

function targetSourceFor(target: ClDiffTarget): TargetSource | undefined {
  if (target.targetBlob) {
    return { kind: "blob", blob: target.targetBlob };
  }
  if (target.targetWorkspacePath && fs.existsSync(target.targetWorkspacePath)) {
    return { kind: "path", path: target.targetWorkspacePath };
  }
  return undefined;
}

function sourceSize(source: TargetSource | undefined): number {
  if (!source) {
    return 0;
  }
  if (source.kind === "blob") {
    return source.blob.length;
  }
  try {
    return fs.statSync(source.path).size;
  } catch {
    return 0;
  }
}

/**
 * The repo-relative path to materialize a target under, or its base name when
 * that path cannot be used safely.
 *
 * A path that escapes the repo would place the copy outside the scratch tree,
 * and an over-long one fails to create on Windows, so both fall back to the
 * base name. That still matches the extension patterns attributes are usually
 * written against; only a path-anchored pattern degrades, and only for a target
 * that could not have been materialized at all otherwise.
 */
function materializedName(target: ClDiffTarget, repoRoot: string, index: number): string {
  const absolute = target.targetWorkspacePath ?? target.workspacePath;
  const relative = absolute ? path.relative(repoRoot, absolute).split(path.sep).join("/") : "";
  const usable =
    relative.length > 0 &&
    !relative.startsWith("../") &&
    relative !== ".." &&
    !path.isAbsolute(relative) &&
    !relative.split("/").includes("..");
  const candidate = usable ? relative : path.basename(absolute ?? String(index));
  if (candidate.length === 0) {
    return String(index);
  }
  return MATERIALIZED_NAME_BUDGET < candidate.length ? path.basename(candidate) || String(index) : candidate;
}

// Keeps the scratch path clear of the Windows MAX_PATH limit once the temp
// root, the side directory and the index segment are added.
const MATERIALIZED_NAME_BUDGET = 150;

function runDiffGroup(
  group: PreparedTarget[],
  groupIndex: number,
  bodies: Map<number, string>,
  tmpDir: string,
  repoRoot: string,
): void {
  const root = path.join(tmpDir, `g${groupIndex}`);
  const baseDir = path.join(root, `${SCRATCH_MARKER}a`);
  const targetDir = path.join(root, `${SCRATCH_MARKER}b`);
  const written: PreparedTarget[] = [];

  for (const item of group) {
    const basePath = path.join(baseDir, String(item.index), item.name);
    const targetPath = path.join(targetDir, String(item.index), item.name);
    if (item.target.action === "delete") {
      writeMaterialized(basePath, item.target.baseBlob ?? Buffer.alloc(0));
      writeMaterialized(targetPath, Buffer.alloc(0));
    } else if (item.target.action === "add") {
      // The target side is written first so a target that cannot be
      // materialized leaves neither side behind, which would otherwise read as
      // a one-sided delete and shift every later section's attribution.
      if (!writeSource(targetPath, item.source)) {
        continue;
      }
      writeMaterialized(basePath, Buffer.alloc(0));
    } else {
      if (!writeSource(targetPath, item.source)) {
        continue;
      }
      writeMaterialized(basePath, item.target.baseBlob ?? Buffer.alloc(0));
    }
    written.push(item);
  }

  if (written.length === 0) {
    return;
  }

  const out = git(["diff", "--no-index", "--no-color", "--", baseDir, targetDir], { cwd: repoRoot }).stdout;
  const sections = out.split(/^diff --git /m).filter((section) => section.length > 0);
  const attributed = new Map<number, string>();
  const fallBack = (): void => {
    for (const item of written) {
      bodies.set(item.index, singleDiffBody(item, baseDir, targetDir, repoRoot));
    }
  };
  // Both sides are read. A section whose two sides disagree is not a plain
  // modification, which is the only shape this layout is meant to produce, so
  // it must not be attributed to either index.
  const fromSide = new RegExp(`${SCRATCH_MARKER}a/(\\d+)/`, "g");
  const toSide = new RegExp(`${SCRATCH_MARKER}b/(\\d+)/`, "g");
  for (const section of sections) {
    const newline = section.indexOf("\n");
    const header = newline === -1 ? section : section.slice(0, newline);
    const from = [...header.matchAll(fromSide)].map((m) => Number(m[1]));
    const to = [...header.matchAll(toSide)].map((m) => Number(m[1]));
    const indices = new Set([...from, ...to]);
    if (indices.size !== 1) {
      // Either the header could not be read, or it spans two targets, which a
      // rename section would do. Attributing it would leave another target
      // rendering an empty diff, so read this group one file at a time instead.
      fallBack();
      return;
    }
    attributed.set([...indices][0], `diff --git ${section}`);
  }
  for (const [index, body] of attributed) {
    bodies.set(index, body);
  }
}

/** Re-read one target on its own, the shape this batching replaces. */
function singleDiffBody(item: PreparedTarget, baseDir: string, targetDir: string, repoRoot: string): string {
  const basePath = path.join(baseDir, String(item.index), item.name);
  const targetPath = path.join(targetDir, String(item.index), item.name);
  return git(["diff", "--no-index", "--no-color", "--", basePath, targetPath], { cwd: repoRoot }).stdout;
}

function writeMaterialized(destPath: string, contents: Buffer): void {
  fs.mkdirSync(path.dirname(destPath), { recursive: true });
  fs.writeFileSync(destPath, contents);
}

function writeSource(destPath: string, source: TargetSource | undefined): boolean {
  if (!source) {
    return false;
  }
  fs.mkdirSync(path.dirname(destPath), { recursive: true });
  if (source.kind === "blob") {
    fs.writeFileSync(destPath, source.blob);
    return true;
  }
  fs.copyFileSync(source.path, destPath);
  return true;
}

function chunkOnly(diff: string): string {
  const firstChunk = diff.search(/^@@ /m);
  return firstChunk === -1 ? diff : diff.slice(firstChunk);
}

type CountLineChangesResultContract = { additions: number; deletions: number };
function countLineChanges(diff: string): CountLineChangesResultContract {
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
