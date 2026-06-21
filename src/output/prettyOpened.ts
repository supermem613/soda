import path from "node:path";
import type { OpenAction } from "../domain/types.js";
import { DEFAULT_CL } from "../domain/types.js";

/**
 * `sd opened -p` (pretty) output formatter — a clean-room re-creation of
 * the visual shape produced by Microsoft's `sdop.cmd` perl wrapper around
 * `sd opened`. Groups files per changelist, prints a yellow header with a
 * 28-underscore separator, then tab-indented file paths with the basename
 * colored per action.
 *
 * Intentionally a pure function: no sidecar I/O, no TTY detection, no
 * stdout writes. Callers feed it the changelist list and color preference
 * and write the returned string. Decoupling keeps the formatter unit-
 * testable without spinning up a TestRepo.
 *
 * Out-of-sync ("not synced") detection is intentionally omitted: real SD
 * had a remote depot to compare against; soda is git-local, so the concept
 * doesn't map cleanly. The hook is left for a future iteration.
 */

export const ANSI = {
  yellow: "\u001b[33m",
  green: "\u001b[32m",
  red: "\u001b[31m",
  cyan: "\u001b[36m",
  reset: "\u001b[0m",
} as const;

const SEPARATOR_WIDTH = 28;

export interface PrettyFile {
  workspacePath: string;
  depotPath: string;
  action: OpenAction;
  type: string;
  haveRev: string;
  /** Owned chunk line ranges for a chunk-split file (e.g. "2-4,7"). */
  chunks?: string;
}

export interface PrettyChangelist {
  cl: string;
  description: string;
  files: PrettyFile[];
}

export interface PrettyOptions {
  color: boolean;
  repoRoot: string;
}

/**
 * Build the full pretty text block for the given changelists. Returns the
 * empty string when nothing is left to show; the caller is responsible for
 * printing the empty-state notice in that case (so it can route to stderr
 * consistently with the non-pretty path).
 *
 * Visibility matches the non-pretty `sd opened`: a non-default changelist is
 * always rendered, even with zero files, so explicitly created or
 * submit-cleared CLs stay visible (this is what lets `opened` absorb the old
 * `sd pending`). Only an empty default CL is dropped, since an empty default
 * is the "nothing opened" state.
 */
export function formatOpenedPretty(
  changelists: PrettyChangelist[],
  opts: PrettyOptions,
): string {
  const visible = changelists.filter((c) => c.files.length > 0 || c.cl !== DEFAULT_CL);
  if (visible.length === 0) {
    return "";
  }

  // `default` is always rendered last (it's the catch-all). Numbered CLs
  // sort lexically among themselves. The CL slug character set includes
  // hex digits, so a slug like "e123.1" would otherwise sort AFTER the
  // string "default", which surprises tools and users alike.
  const ordered = [...visible].sort((a, b) => {
    if (a.cl === DEFAULT_CL && b.cl !== DEFAULT_CL) {
      return 1;
    }
    if (b.cl === DEFAULT_CL && a.cl !== DEFAULT_CL) {
      return -1;
    }
    return a.cl < b.cl ? -1 : a.cl > b.cl ? 1 : 0;
  });

  const out: string[] = [];
  for (const c of ordered) {
    out.push(renderChangelist(c, opts));
  }
  return out.join("");
}

function renderChangelist(c: PrettyChangelist, opts: PrettyOptions): string {
  const count = c.files.length;
  const noun = count === 1 ? "file" : "files";
  const descSuffix = describeSuffix(c);
  const headerText = `${c.cl} (${count} ${noun})${descSuffix}`;
  const separator = "_".repeat(SEPARATOR_WIDTH);

  const wrap = opts.color ? (s: string) => `${ANSI.yellow}${s}${ANSI.reset}` : (s: string) => s;

  const lines: string[] = [];
  lines.push("\n");
  lines.push(`${wrap(headerText)}\n`);
  lines.push(`${wrap(separator)}\n`);
  lines.push("\n");

  const sortedFiles = [...c.files].sort((a, b) => {
    const ka = relPath(a.workspacePath, opts.repoRoot).toLowerCase();
    const kb = relPath(b.workspacePath, opts.repoRoot).toLowerCase();
    return ka < kb ? -1 : ka > kb ? 1 : 0;
  });
  for (const f of sortedFiles) {
    lines.push(renderFile(f, opts));
  }
  lines.push("\n");

  return lines.join("");
}

function describeSuffix(c: PrettyChangelist): string {
  if (c.cl === DEFAULT_CL) {
    return "";
  }
  const first = firstNonEmptyLine(c.description);
  return first ? ` - ${first}` : "";
}

function firstNonEmptyLine(s: string): string {
  for (const raw of s.split(/\r?\n/)) {
    const t = raw.trim();
    if (t) {
      return t;
    }
  }
  return "";
}

function renderFile(f: PrettyFile, opts: PrettyOptions): string {
  const rel = relPath(f.workspacePath, opts.repoRoot);
  const lastSlash = rel.lastIndexOf("\\");
  const dirpart = lastSlash >= 0 ? rel.slice(0, lastSlash + 1) : "";
  const basename = lastSlash >= 0 ? rel.slice(lastSlash + 1) : rel;
  const colored = opts.color ? colorBasename(basename, f.action) : basename;
  const chunks = f.chunks ? ` [chunks ${f.chunks}]` : "";
  return `\t${dirpart}${colored}${chunks}\n`;
}

function relPath(workspacePath: string, repoRoot: string): string {
  const rel = path.relative(repoRoot, workspacePath);
  return rel.split(/[\\/]/).join("\\");
}

function colorBasename(name: string, action: OpenAction): string {
  const color = colorForAction(action);
  return color ? `${color}${name}${ANSI.reset}` : name;
}

function colorForAction(action: OpenAction): string | null {
  switch (action) {
    case "add":
      return ANSI.green;
    case "edit":
      return ANSI.yellow;
    case "delete":
      return ANSI.red;
    case "branch":
      return ANSI.cyan;
    case "integrate":
      return null;
  }
}
