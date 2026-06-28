// In-process git remotes (push / fetch / ls-remote) for the zero-IO PAL.
//
// The remote is a real on-disk bare repo the test created outside soda. These
// operations read and write its LOOSE object DB and refs directly (no git
// subprocess), transferring objects to/from the in-memory store. Fast-forward
// and --force-with-lease semantics are enforced against the remote ref so the
// stream-publish lease tests behave exactly as with real git.

import { MemGitRepo } from "./repo.js";
import { readLoose, writeLoose, readRef, writeRef, listRefs } from "./objectdb.js";

export interface RemoteResult {
  status: number;
  stdout: Buffer;
  stderr: string;
}

function ok(stdout = ""): RemoteResult {
  return { status: 0, stdout: Buffer.from(stdout, "utf8"), stderr: "" };
}
function fail(stderr: string, status = 1): RemoteResult {
  return { status, stdout: Buffer.alloc(0), stderr };
}

/** Every object oid reachable from `start` in the in-memory store. */
function reachableInMemory(repo: MemGitRepo, start: string): string[] {
  const seen = new Set<string>();
  const stack = [start];
  while (stack.length > 0) {
    const oid = stack.pop() as string;
    if (seen.has(oid) || !repo.hasObject(oid)) {
      continue;
    }
    seen.add(oid);
    const obj = repo.readObject(oid);
    if (obj.type === "commit") {
      const c = repo.parseCommit(oid);
      stack.push(c.tree, ...c.parents);
    } else if (obj.type === "tree") {
      for (const e of repo.parseTree(oid)) {
        stack.push(e.oid);
      }
    }
  }
  return [...seen];
}

/** Import every object reachable from `start` in the remote into the in-memory store. */
function importReachable(repo: MemGitRepo, remoteDir: string, start: string): void {
  const seen = new Set<string>();
  const stack = [start];
  while (stack.length > 0) {
    const oid = stack.pop() as string;
    if (seen.has(oid)) {
      continue;
    }
    seen.add(oid);
    if (!repo.hasObject(oid)) {
      const obj = readLoose(remoteDir, oid);
      if (!obj) {
        continue;
      }
      repo.writeObject(obj.type, obj.body);
    }
    const obj = repo.readObject(oid);
    if (obj.type === "commit") {
      const c = repo.parseCommit(oid);
      stack.push(c.tree, ...c.parents);
    } else if (obj.type === "tree") {
      for (const e of repo.parseTree(oid)) {
        stack.push(e.oid);
      }
    }
  }
}

/** `git push [--force-with-lease=ref:old] <remote> <sha>:refs/heads/<branch>`. */
export function push(
  repo: MemGitRepo,
  remoteDir: string,
  sha: string,
  branch: string,
  lease?: { ref: string; old: string },
): RemoteResult {
  const refName = `refs/heads/${branch}`;
  const current = readRef(remoteDir, refName);
  if (lease) {
    // The remote ref must be exactly the leased tip, else someone moved it.
    const leasedOld = lease.old === "" ? null : lease.old;
    if (current !== leasedOld) {
      return fail("! [rejected] (stale info)\nUpdates were rejected because the remote ref moved.\n");
    }
  } else if (current !== null && current !== sha) {
    // Plain push must fast-forward: the remote tip must be an ancestor of sha,
    // and we must actually know that tip (an unknown tip means the remote moved
    // under us). Either way a non-ff is rejected.
    if (!repo.hasObject(current) || !repo.isAncestor(current, sha)) {
      return fail("! [rejected] (non-fast-forward)\nUpdates were rejected; fetch first.\n");
    }
  }
  for (const oid of reachableInMemory(repo, sha)) {
    const obj = repo.readObject(oid);
    writeLoose(remoteDir, oid, obj.type, obj.body);
  }
  writeRef(remoteDir, refName, sha);
  return ok();
}

/** `git fetch --quiet <remote> [branch]`: import branch(es) and set tracking refs. */
export function fetch(repo: MemGitRepo, remoteName: string, remoteDir: string, branch?: string): RemoteResult {
  if (branch) {
    const tip = readRef(remoteDir, `refs/heads/${branch}`);
    if (!tip) {
      return fail(`fatal: couldn't find remote ref ${branch}\n`);
    }
    importReachable(repo, remoteDir, tip);
    repo.setRef("FETCH_HEAD", tip);
    repo.setRef(`refs/remotes/${remoteName}/${branch}`, tip);
    return ok();
  }
  // No branch: fetch every head into refs/remotes/<remote>/*.
  let last: string | null = null;
  for (const [name, oid] of listRefs(remoteDir)) {
    if (!name.startsWith("refs/heads/")) {
      continue;
    }
    const b = name.slice("refs/heads/".length);
    importReachable(repo, remoteDir, oid);
    repo.setRef(`refs/remotes/${remoteName}/${b}`, oid);
    last = oid;
  }
  if (last) {
    repo.setRef("FETCH_HEAD", last);
  }
  return ok();
}

/** `git ls-remote <remote> [branch]`: list the remote refs as "<sha>\t<refname>". */
export function lsRemote(remoteDir: string, branch?: string): RemoteResult {
  const refs = listRefs(remoteDir);
  const head = readRef(remoteDir, "HEAD");
  const lines: string[] = [];
  if (head && !branch) {
    lines.push(`${head}\tHEAD`);
  }
  for (const [name, oid] of [...refs.entries()].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    if (branch && name !== `refs/heads/${branch}` && name !== branch) {
      continue;
    }
    lines.push(`${oid}\t${name}`);
  }
  return ok(lines.map((l) => `${l}\n`).join(""));
}
