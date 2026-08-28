import type { ReviewFileIndexEntry } from "./fileIndex.js";
import { reviewFileMatchesQuery } from "./fileNav.js";
import { isRuntimeNumber } from "../domain/runtime-type.js";

export interface ReviewPathTreeFile {
  kind: "file";
  name: string;
  path: string;
  entry: ReviewFileIndexEntry;
  additions: number;
  deletions: number;
  fileCount: 1;
}

export interface ReviewPathTreeDir {
  kind: "dir";
  name: string;
  path: string;
  children: ReviewPathTreeNode[];
  additions: number;
  deletions: number;
  fileCount: number;
}

export type ReviewPathTreeNode = ReviewPathTreeDir | ReviewPathTreeFile;

export interface ReviewPathTreeFlatRowBase {
  depth: number;
  path: string;
  name: string;
}

export type ReviewPathTreeFlatRow =
  | (ReviewPathTreeFlatRowBase & {
      kind: "dir";
      expanded: boolean;
      additions: number;
      deletions: number;
      fileCount: number;
    })
  | (ReviewPathTreeFlatRowBase & {
      kind: "file";
      entry: ReviewFileIndexEntry;
      additions: number;
      deletions: number;
    });

interface MutableDir {
  kind: "dir";
  name: string;
  path: string;
  dirs: Map<string, MutableDir>;
  files: ReviewPathTreeFile[];
}

function normalizePath(path: string): string {
  return String(path ?? "").split("\\").join("/").replace(/^\/+/, "");
}

function segmentName(segment: string): string {
  return segment || "";
}

function createMutableDir(name: string, dirPath: string): MutableDir {
  return {
    kind: "dir",
    name,
    path: dirPath,
    dirs: new Map(),
    files: [],
  };
}

function ensureChildDir(parent: MutableDir, segment: string): MutableDir {
  const existing = parent.dirs.get(segment);
  if (existing) {
    return existing;
  }
  const childPath = parent.path ? `${parent.path}/${segment}` : segment;
  const created = createMutableDir(segmentName(segment), childPath);
  parent.dirs.set(segment, created);
  return created;
}

function countOrZero(value: number | null | undefined): number {
  return isRuntimeNumber(value) && Number.isFinite(value) ? value : 0;
}

function freezeDir(node: MutableDir): ReviewPathTreeDir {
  const childDirs = [...node.dirs.values()].map(freezeDir);
  const childFiles = [...node.files];
  const children: ReviewPathTreeNode[] = [...childDirs, ...childFiles].sort((a, b) => {
    const byName = a.name.localeCompare(b.name);
    if (byName !== 0) {
      return byName;
    }
    if (a.kind !== b.kind) {
      return a.kind === "dir" ? -1 : 1;
    }
    if (a.kind === "file" && b.kind === "file") {
      return a.entry.cl.localeCompare(b.entry.cl);
    }
    return 0;
  });
  let additions = 0;
  let deletions = 0;
  let fileCount = 0;
  for (const child of children) {
    additions += child.additions;
    deletions += child.deletions;
    fileCount += child.fileCount;
  }
  return {
    kind: "dir",
    name: node.name,
    path: node.path,
    children,
    additions,
    deletions,
    fileCount,
  };
}

/** Build a path-first tree projection. Leaves keep full ReviewFileIndexEntry (including CL). */
export function buildReviewPathTree(
  entries: readonly ReviewFileIndexEntry[],
): ReviewPathTreeDir {
  const root = createMutableDir("", "");
  for (const entry of entries) {
    const normalized = normalizePath(entry.path);
    const segments = normalized.split("/").filter(Boolean);
    if (segments.length === 0) {
      continue;
    }
    let cursor = root;
    for (let i = 0; i < segments.length - 1; i += 1) {
      cursor = ensureChildDir(cursor, segments[i]!);
    }
    const leafName = segments[segments.length - 1]!;
    cursor.files.push({
      kind: "file",
      name: leafName,
      path: normalized,
      entry,
      additions: countOrZero(entry.additions),
      deletions: countOrZero(entry.deletions),
      fileCount: 1,
    });
  }
  return freezeDir(root);
}

function filterNode(node: ReviewPathTreeNode, query: string): ReviewPathTreeNode | null {
  if (node.kind === "file") {
    return reviewFileMatchesQuery(node.entry, query) ? node : null;
  }
  const children = node.children
    .map((child) => filterNode(child, query))
    .filter((child): child is ReviewPathTreeNode => child !== null);
  if (children.length === 0) {
    return null;
  }
  let additions = 0;
  let deletions = 0;
  let fileCount = 0;
  for (const child of children) {
    additions += child.additions;
    deletions += child.deletions;
    fileCount += child.fileCount;
  }
  return {
    kind: "dir",
    name: node.name,
    path: node.path,
    children,
    additions,
    deletions,
    fileCount,
  };
}

/** Drop non-matching leaves and empty directories. Empty query returns the input tree. */
export function filterReviewPathTree(
  root: ReviewPathTreeDir,
  query: string,
): ReviewPathTreeDir {
  const filtered = filterNode(root, query);
  if (!filtered || filtered.kind !== "dir") {
    return {
      kind: "dir",
      name: root.name,
      path: root.path,
      children: [],
      additions: 0,
      deletions: 0,
      fileCount: 0,
    };
  }
  return filtered;
}

export interface FlattenReviewPathTreeOptions {
  expandAll?: boolean;
  expandedPaths?: ReadonlySet<string>;
}

function isExpanded(
  dirPath: string,
  options: FlattenReviewPathTreeOptions,
): boolean {
  if (options.expandAll) {
    return true;
  }
  const expanded = options.expandedPaths;
  if (!expanded) {
    // Default: expand root only.
    return dirPath === "";
  }
  return expanded.has(dirPath);
}

/** Depth-first flatten for sidebar rendering. Root itself is not emitted. */
export function flattenReviewPathTree(
  root: ReviewPathTreeDir,
  options: FlattenReviewPathTreeOptions = {},
): ReviewPathTreeFlatRow[] {
  const rows: ReviewPathTreeFlatRow[] = [];

  function walk(node: ReviewPathTreeNode, depth: number): void {
    if (node.kind === "file") {
      rows.push({
        kind: "file",
        depth,
        path: node.path,
        name: node.name,
        entry: node.entry,
        additions: node.additions,
        deletions: node.deletions,
      });
      return;
    }
    const expanded = isExpanded(node.path, options);
    rows.push({
      kind: "dir",
      depth,
      path: node.path,
      name: node.name || "/",
      expanded,
      additions: node.additions,
      deletions: node.deletions,
      fileCount: node.fileCount,
    });
    if (!expanded) {
      return;
    }
    for (const child of node.children) {
      walk(child, depth + 1);
    }
  }

  for (const child of root.children) {
    walk(child, 0);
  }
  return rows;
}
