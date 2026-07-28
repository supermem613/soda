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
export function expandWildcardArgs(
  args: string[],
  opened: OpenedRef[],
): { expanded: string[]; unmatched: string[] } {
  return expandPathArgs(args, opened, process.cwd());
}

export function expandPathArgs(
  args: string[],
  opened: OpenedRef[],
  cwdAbs: string,
): { expanded: string[]; unmatched: string[] } {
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
        } catch (error) {
          if ((error as NodeJS.ErrnoException).code !== "ENOENT") {
            throw error;
          }
        }
      }
      if (openedUnderArg || argStats?.isDirectory()) {
        throw new SodaError({
          sdMessage: `soda: ${arg} is a directory, not an opened-file selector.`,
          hint: `Use ${arg}/... to select the opened files under it, or name an opened file.`,
        });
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

function normalizePath(abs: string): string {
  const canonical = abs.split("\\").join("/").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}
