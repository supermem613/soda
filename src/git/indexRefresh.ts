import { pal } from "./pal.js";

const NULL_OID = "0000000000000000000000000000000000000000";

// Short jittered backoff between index-lock contention retries, capped well
// under a second. This is a retry poll of a contended lock, not a blind wait.
function indexRefreshBackoffMs(attempt: number): number {
  const base = Math.min(400, 10 * 2 ** Math.min(attempt, 5));
  return base + Math.floor(Math.random() * base);
}

function sleepForContention(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Refresh the user's real .git/index to match a commit for a specific set of
 * paths, without resetting the whole index (which would clobber work the user
 * staged outside soda).
 *
 * The whole path set is settled in ONE `update-index --index-info` write. An
 * earlier version issued one `update-index --cacheinfo` per path, so an N-file
 * refresh took N separate .git/index.lock acquisitions. A concurrent git
 * process (an editor, a status poll) holding the lock during any one of those
 * writes failed it, the failure was only warned about, and that path kept its
 * pre-refresh blob and surfaced as a phantom opened/dirty file. One atomic
 * write plus a bounded retry on lock contention closes that window.
 *
 * The commit is already durable when a caller reaches here, so a lock that
 * outlasts every retry must never throw: warn loudly with the exact recovery
 * instead of silently leaving a stale index entry behind.
 */
export async function refreshUserIndexFromCommit(repoRoot: string, commit: string, paths: string[]): Promise<void> {
  if (paths.length === 0) {
    return;
  }
  const lines: string[] = [];
  for (const rel of paths) {
    const ls = pal.commit.lsTreePath(commit, rel, repoRoot);
    const line = ls.stdout.trim();
    if (!line) {
      // Absent from the commit tree (a delete): mode 0 removes the index entry.
      lines.push(`0 ${NULL_OID}\t${rel}`);
      continue;
    }
    const m = line.match(/^(\d+) \w+ ([0-9a-f]+)\t/);
    if (!m) {
      continue;
    }
    lines.push(`${m[1]} ${m[2]}\t${rel}`);
  }
  if (lines.length === 0) {
    return;
  }
  const indexInfo = `${lines.join("\n")}\n`;

  const attempts = 6;
  let lastStderr = "";
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    const r = pal.index.updateIndexInfo(indexInfo, { cwd: repoRoot });
    if (r.status === 0) {
      return;
    }
    lastStderr = r.stderr.trim();
    if (attempt < attempts - 1) {
      await sleepForContention(indexRefreshBackoffMs(attempt));
    }
  }
  process.stderr.write(
    `soda: warning: could not refresh the git index for path(s) after ${attempts} attempts: ` +
      `${lastStderr || "unknown error"}. Run 'git reset -- ${paths.join(" ")}' to clear any stale index entry.\n`,
  );
}
