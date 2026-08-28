import { readLoose, writeLoose, readRef, writeRef, listRefs } from "./objectdb.js";
import type { GitObjectType } from "./objects.js";

interface MemGitRepoLike {
  hasObject(oid: string): boolean;
  readObject(oid: string): { type: GitObjectType; body: Buffer };
  parseCommit(oid: string): { tree: string; parents: string[]; author: unknown; committer: unknown; message: string };
  parseTree(treeOid: string): Array<{ mode: string; name: string; oid: string }>;
  writeObject(type: string, body: Buffer): string;
  isAncestor(ancestor: string, descendant: string): boolean;
  setRef(name: string, oid: string): void;
}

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

function reachableInMemory(repo: MemGitRepoLike, start: string): string[] {
  const seen = new Set<string>();
  const stack = [start];
  while (stack.length > 0) {
    const oid = /* SAFETY: asserted as string. */ stack.pop() as string;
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

function importReachable(repo: MemGitRepoLike, remoteDir: string, start: string): void {
  const seen = new Set<string>();
  const stack = [start];
  while (stack.length > 0) {
    const oid = /* SAFETY: asserted as string. */ stack.pop() as string;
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

export function push(
  repo: MemGitRepoLike,
  remoteDir: string,
  sha: string,
  branch: string,
  lease?: { ref: string; old: string },
): RemoteResult {
  const refName = `refs/heads/${branch}`;
  const current = readRef(remoteDir, refName);
  if (lease) {
    const leasedOld = lease.old === "" ? null : lease.old;
    if (current !== leasedOld) {
      return fail("! [rejected] (stale info)\nUpdates were rejected because the remote ref moved.\n");
    }
  } else if (current !== null && current !== sha) {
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

export function fetch(repo: MemGitRepoLike, remoteName: string, remoteDir: string, branch?: string): RemoteResult {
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
