import path from "node:path";
import { SodaError } from "../errors.js";
import { fs } from "../platform/hostFs.js";
import { globToRegex } from "./files.js";

/**
 * A wildcard arg carries at least one glob metacharacter. `...` matches any
 * depth, `*` matches within a path segment, `?` matches one character. A bare
 * directory is rejected with a dir/... hint. Every other bare literal is left
 * untouched so the caller's not-opened error path still fires for a typo.
 */
export function hasWildcard(arg: string): boolean {
  return arg.includes("*") || arg.includes("?") || arg.includes("...");
}

export interface OpenedRef {
  /** Repo-relative POSIX path, the surface a glob matches against. */
  rel: string;
  /** Absolute workspace path the downstream command consumes. */
  abs: string;
}

/**
 * Expand wildcard path args against the set of currently-opened files. Each
 * wildcard arg becomes the absolute paths of every opened file it matches. A bare
 * directory is rejected with a dir/... hint. Every other literal arg passes
 * through verbatim. A wildcard that matches nothing is reported in `unmatched`
 * so the caller can fail loudly rather than silently reverting or assigning
 * nothing.
 *
 * Downstream callers dedupe by normalized path, so this does not dedupe across
 * a literal and a wildcard that name the same file.
 */
type ExpandWildcardArgsResultContract = { expanded: string[]; unmatched: string[] };
export function expandWildcardArgs(
  args: string[],
  opened: OpenedRef[],
): ExpandWildcardArgsResultContract {
  return expandPathArgs(args, opened, process.cwd());
}

type ExpandPathArgsResultContract = { expanded: string[]; unmatched: string[] };
export function expandPathArgs(
  args: string[],
  opened: OpenedRef[],
  cwdAbs: string,
): ExpandPathArgsResultContract {
  const expanded: string[] = [];
  const unmatched: string[] = [];
  for (const arg of args) {
    if (arg === ".") {
      const matches = opened.filter((o) => isPathWithin(o.abs, cwdAbs));
      if (matches.length === 0) {
        unmatched.push(arg);
        continue;
      }
      for (const m of matches) {
        expanded.push(m.abs);
      }
      continue;
    }
    if (!hasWildcard(arg)) {
      const depotRel = depotLiteralRel(arg);
      if (depotRel !== null) {
        if (opened.some((o) => normalizeRel(o.rel) === normalizeRel(depotRel))) {
          expanded.push(arg);
          continue;
        }
        if (opened.some((o) => normalizeRel(o.rel) !== normalizeRel(depotRel) && isRelWithin(o.rel, depotRel))) {
          throwDirectorySelectorError(arg);
        }
        expanded.push(arg);
        continue;
      }

      const argAbs = path.resolve(cwdAbs, arg);
      if (opened.some((o) => normalizePath(o.abs) === normalizePath(argAbs))) {
        expanded.push(arg);
        continue;
      }
      const openedUnderArg = opened.some((o) => normalizePath(o.abs) !== normalizePath(argAbs) && isPathWithin(o.abs, argAbs));
      let argStats: ReturnType<typeof fs.statSync> | undefined;
      if (!openedUnderArg) {
        try {
          argStats = fs.statSync(argAbs, { throwIfNoEntry: false });
        } catch {
          argStats = undefined;
        }
      }
      if (openedUnderArg || argStats?.isDirectory()) {
        throwDirectorySelectorError(arg);
      }
      expanded.push(arg);
      continue;
    }
    const pattern = arg.replace(/^\/\/depot\//, "");
    const re = globToRegex(pattern);
    const matches = opened.filter((o) => re.test(o.rel));
    if (matches.length === 0) {
      unmatched.push(arg);
      continue;
    }
    for (const m of matches) {
      expanded.push(m.abs);
    }
  }
  return { expanded, unmatched };
}

function isPathWithin(abs: string, cwdAbs: string): boolean {
  const rel = path.relative(cwdAbs, abs);
  return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel));
}

function isRelWithin(relPath: string, parentRel: string): boolean {
  const child = normalizeRel(relPath);
  const parent = normalizeRel(parentRel);
  return child.startsWith(`${parent}/`);
}

function depotLiteralRel(arg: string): string | null {
  if (!arg.startsWith("//depot/")) {
    return null;
  }
  return arg.slice("//depot/".length);
}

function selectorHint(arg: string): string {
  const depotRel = depotLiteralRel(arg);
  const raw = depotRel ?? arg;
  const normalized = raw.replace(/\\/g, "/").replace(/\/+$/g, "");
  return `${normalized}/...`;
}

function throwDirectorySelectorError(arg: string): never {
  throw new SodaError({
    sdMessage: `soda: ${arg} is a directory, not a file selector.`,
    hint: `Use ${selectorHint(arg)} to select files under it, or name a file.`,
  });
}

function normalizeRel(relPath: string): string {
  const canonical = relPath.replace(/\\/g, "/").replace(/^\/+/, "").replace(/\/+$/g, "").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}

function normalizePath(abs: string): string {
  const canonical = abs.split("\\").join("/").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}
