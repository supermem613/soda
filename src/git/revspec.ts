import { git, resolveCommit } from "./plumbing.js";

/**
 * Split a `<path>@<rev>` filespec into its path and revision halves. A bare
 * path with no `@` yields a null rev. An empty path (the `@<rev>` form) yields
 * an empty-string path so the caller can supply its own default.
 */
type SplitPathRevResultContract = { path: string; rev: string | null };
export function splitPathRev(raw: string): SplitPathRevResultContract {
  const at = raw.indexOf("@");
  if (at < 0) {
    return { path: raw, rev: null };
  }
  return { path: raw.substring(0, at), rev: raw.substring(at + 1) || null };
}

// SD-style `YYYY/MM/DD` (optionally with time) date revspec. git accepts the
// dashed form natively, so we translate before handing it to rev-list.
const DATE_RE = /^\d{4}\/\d{1,2}\/\d{1,2}([T :]\d{1,2}:\d{1,2}(:\d{1,2})?)?$/;

/**
 * Resolve a revision token to a full commit sha, or null when it names no
 * commit. Accepts a date form (`YYYY/MM/DD` → the commit at or before that
 * date on HEAD) and any git rev expression (sha, short sha, branch, tag,
 * HEAD~N). The shared vocabulary keeps `sd print`/`sd files` revspecs aligned
 * with the `sd sync @<rev>` forms a user already knows.
 */
export function resolveRev(rev: string, repoRoot: string): string | null {
  if (DATE_RE.test(rev)) {
    const gitDate = rev.replace(/\//g, "-");
    const r = git(["rev-list", "-1", `--before=${gitDate}`, "HEAD"], { cwd: repoRoot });
    return r.stdout.trim() || null;
  }
  return resolveCommit(rev, repoRoot);
}
