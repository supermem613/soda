import { pal } from "./pal.js";
import type { GitResult } from "./plumbing.js";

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

const INDEX_REFRESH_ATTEMPTS = 6;

export async function retryIndexWrite(write: () => GitResult): Promise<GitResult> {
  let result: GitResult;
  for (let attempt = 0; ; attempt += 1) {
    result = write();
    if (result.status === 0 || attempt === INDEX_REFRESH_ATTEMPTS - 1) {
      return result;
    }
    await sleepForContention(indexRefreshBackoffMs(attempt));
  }
}

/**
 * Refresh the user's real .git/index to match a commit for a specific set of
 * paths, without resetting the whole index (which would clobber work the user
 * staged outside soda).
 *
 * The commit tree is read for every path through the batched `ls-tree -r -z`
 * reader, which splits only into argv-budget-sized spawns so a very large
 * submit cannot overflow the command line. An earlier version spawned one
 * `ls-tree` per path, so a K-file refresh paid K git spawns on top of the
 * batched index write.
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

  // Resolve the tree entry for every path in one ls-tree spawn. The earlier
  // form spawned one ls-tree per path, so a K-path refresh paid K spawns on top
  // of the single batched index write.
  const ls = pal.commit.lsTreeInfoZ(commit, paths, repoRoot);
  if (ls.status !== 0) {
    // A read failure must never be treated as a set of deletes, which would
    // strip every path from the index. The commit is durable, so warn loudly
    // with the exact recovery and leave the index untouched.
    process.stderr.write(
      `soda: warning: could not read the commit tree to refresh the git index for path(s): ` +
        `${ls.stderr.trim() || "unknown error"}. Run 'git reset -- ${paths.join(" ")}' to clear any stale index entry.\n`,
    );
    return;
  }

  const treeEntries = new Map<string, { mode: string; oid: string }>();
  for (const entry of ls.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("\t");
    if (tab < 0) {
      continue;
    }
    const m = entry.slice(0, tab).match(/^(\d+) \w+ ([0-9a-f]+)$/);
    if (!m) {
      continue;
    }
    treeEntries.set(entry.slice(tab + 1), { mode: m[1], oid: m[2] });
  }

  const lines: string[] = [];
  for (const rel of paths) {
    const found = treeEntries.get(rel);
    if (!found) {
      // Absent from the commit tree, so this is a delete. Mode 0 removes the
      // index entry.
      lines.push(`0 ${NULL_OID}\t${rel}`);
      continue;
    }
    lines.push(`${found.mode} ${found.oid}\t${rel}`);
  }
  if (lines.length === 0) {
    return;
  }
  const indexInfo = `${lines.join("\n")}\n`;

  const result = await retryIndexWrite(() => pal.index.updateIndexInfo(indexInfo, { cwd: repoRoot }));
  if (result.status === 0) {
    return;
  }
  process.stderr.write(
    `soda: warning: could not refresh the git index for path(s) after ${INDEX_REFRESH_ATTEMPTS} attempts: ` +
      `${result.stderr.trim() || "unknown error"}. Run 'git reset -- ${paths.join(" ")}' to clear any stale index entry.\n`,
  );
}
