// In-memory git repository model for MemoryPal: an object store, refs, and a
// flat index, plus the tree read/write that submit relies on. Everything here
// stays byte-faithful to git (see objects.ts) so oids round-trip with a real
// repo. No subprocess, no disk: objects and refs live in maps.

import { buildTree, hashObject, type GitObjectType, type ObjectFormat, type TreeEntry } from "./objects.js";

export interface StoredObject {
  type: GitObjectType;
  body: Buffer;
}

/** One flat index entry, keyed by repo-relative slash path. */
export interface IndexEntry {
  mode: string;
  oid: string;
  path: string;
}

export interface CommitIdent {
  name: string;
  email: string;
  when: number;
  tz: string;
}

export interface ParsedCommit {
  tree: string;
  parents: string[];
  message: string;
  author: CommitIdent;
  committer: CommitIdent;
}

interface TreeNode {
  files: Map<string, { mode: string; oid: string }>;
  dirs: Map<string, TreeNode>;
}

function emptyNode(): TreeNode {
  return { files: new Map(), dirs: new Map() };
}

/** Parse a git ident line tail: `Name <email> <when> <tz>`. */
function parseIdent(tail: string): CommitIdent {
  const m = tail.match(/^(.*) <(.*)> (\d+) ([+-]\d{4})\s*$/);
  if (!m) {
    return { name: tail.trim(), email: "", when: 0, tz: "+0000" };
  }
  return { name: m[1], email: m[2], when: parseInt(m[3], 10), tz: m[4] };
}

export class MemGitRepo {
  private readonly objects: Map<string, StoredObject>;
  /** Loose/packed refs: full refname -> oid. */
  private readonly refs: Map<string, string>;
  private readonly objectFormat: ObjectFormat;
  /** HEAD is either a symref ("ref: refs/heads/x") or a detached oid. */
  private head = "ref: refs/heads/main";
  /** The flat staging index, path -> entry. */
  private index = new Map<string, IndexEntry>();

  constructor(
    shared?: { objects: Map<string, StoredObject>; refs: Map<string, string> },
    objectFormat: ObjectFormat = "sha1",
  ) {
    this.objects = shared?.objects ?? new Map<string, StoredObject>();
    this.refs = shared?.refs ?? new Map<string, string>();
    this.objectFormat = objectFormat;
  }

  linkedWorktree(): MemGitRepo {
    return new MemGitRepo({ objects: this.objects, refs: this.refs }, this.objectFormat);
  }

  clonedRepo(): MemGitRepo {
    const repo = new MemGitRepo({ objects: this.objects, refs: new Map(this.refs) }, this.objectFormat);
    repo.head = this.head;
    repo.index = new Map([...this.index].map(([key, entry]) => [key, { ...entry }]));
    return repo;
  }

  getObjectFormat(): ObjectFormat {
    return this.objectFormat;
  }

  // --- object store -------------------------------------------------------

  writeObject(type: GitObjectType, body: Buffer): string {
    const { oid, stored } = hashObject(type, body, this.objectFormat);
    this.objects.set(oid, { type, body });
    void stored;
    return oid;
  }

  hasObject(oid: string): boolean {
    return this.objects.has(oid);
  }

  /** Every stored object, for flushing the in-memory store to a real .git. */
  objectEntries(): Array<{ oid: string; type: GitObjectType; body: Buffer }> {
    const out: Array<{ oid: string; type: GitObjectType; body: Buffer }> = [];
    for (const [oid, obj] of this.objects) {
      out.push({ oid, type: obj.type, body: obj.body });
    }
    return out;
  }

  readObject(oid: string): StoredObject {
    const obj = this.objects.get(oid);
    if (!obj) {
      throw new Error(`memgit: object not found: ${oid}`);
    }
    return obj;
  }

  writeBlob(content: Buffer): string {
    return this.writeObject("blob", content);
  }

  /** Blob oid without storing the object (git hash-object without -w). */
  hashBlobNoWrite(content: Buffer): string {
    return hashObject("blob", content, this.objectFormat).oid;
  }

  private isFullOid(spec: string): boolean {
    return /^[0-9a-f]+$/.test(spec) && spec.length === (this.objectFormat === "sha256" ? 64 : 40);
  }

  /** Resolve a string to a stored object oid: a full oid, or a rev expression. */
  tryResolveOid(spec: string): string | null {
    if (this.isFullOid(spec) && this.objects.has(spec)) {
      return spec;
    }
    const commit = this.resolveRevToCommit(spec);
    return commit ?? null;
  }

  // --- refs ---------------------------------------------------------------

  setRef(name: string, oid: string): void {
    this.refs.set(name, oid);
  }

  deleteRef(name: string): void {
    this.refs.delete(name);
  }

  getRef(name: string): string | null {
    return this.refs.get(name) ?? null;
  }

  setHead(target: string): void {
    this.head = target;
  }

  /** The literal HEAD content: a symref string or a detached oid. */
  headRaw(): string {
    return this.head;
  }

  /** Resolve HEAD (following a symref) to an oid, or null when unborn. */
  resolveHead(): string | null {
    if (this.head.startsWith("ref: ")) {
      return this.getRef(this.head.slice(5).trim());
    }
    return this.head || null;
  }

  // --- index --------------------------------------------------------------

  clearIndex(): void {
    this.index.clear();
  }

  /** Seed the index from a tree, recursively, mirroring `git read-tree`. */
  readTree(treeOid: string): void {
    this.index.clear();
    for (const e of this.readTreeEntries(treeOid)) {
      this.index.set(e.path, e);
    }
  }

  /** Flatten a tree object to flat index entries (recursive). */
  readTreeEntries(treeOid: string): IndexEntry[] {
    const out: IndexEntry[] = [];
    const walk = (tree: string, prefix: string): void => {
      for (const e of this.parseTree(tree)) {
        const full = prefix ? `${prefix}/${e.name}` : e.name;
        if (e.mode === "40000") {
          walk(e.oid, full);
        } else {
          out.push({ mode: e.mode, oid: e.oid, path: full });
        }
      }
    };
    walk(treeOid, "");
    return out;
  }

  updateIndexAdd(path: string, mode: string, oid: string): void {
    this.index.set(path, { mode, oid, path });
  }

  updateIndexRemove(path: string): void {
    this.index.delete(path);
  }

  indexEntries(): IndexEntry[] {
    return [...this.index.values()].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  }

  /** Build nested trees from the flat index and return the root tree oid. */
  writeTree(): string {
    return this.writeTreeFromEntries(this.indexEntries());
  }

  /** Build nested trees from an arbitrary flat entry set and return the oid. */
  writeTreeFromEntries(entries: readonly IndexEntry[]): string {
    const root = emptyNode();
    for (const entry of entries) {
      const parts = entry.path.split("/");
      let node = root;
      for (let i = 0; i < parts.length - 1; i += 1) {
        const dir = parts[i];
        let next = node.dirs.get(dir);
        if (!next) {
          next = emptyNode();
          node.dirs.set(dir, next);
        }
        node = next;
      }
      node.files.set(parts[parts.length - 1], { mode: entry.mode, oid: entry.oid });
    }
    return this.writeNode(root);
  }

  /** All refs whose name starts with `prefix` (default: every ref). */
  listRefs(prefix = ""): Array<{ name: string; oid: string }> {
    const out: Array<{ name: string; oid: string }> = [];
    for (const [name, oid] of this.refs) {
      if (name.startsWith(prefix)) {
        out.push({ name, oid });
      }
    }
    out.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    return out;
  }

  private writeNode(node: TreeNode): string {
    const entries: TreeEntry[] = [];
    for (const [name, f] of node.files) {
      entries.push({ mode: f.mode, name, oid: f.oid });
    }
    for (const [name, dir] of node.dirs) {
      entries.push({ mode: "40000", name, oid: this.writeNode(dir) });
    }
    const { oid, body } = buildTree(entries, this.objectFormat);
    if (!this.objects.has(oid)) {
      this.objects.set(oid, { type: "tree", body });
    }
    return oid;
  }

  /** Parse a tree object's entries (one level). */
  parseTree(treeOid: string): TreeEntry[] {
    const obj = this.readObject(treeOid);
    if (obj.type !== "tree") {
      throw new Error(`memgit: ${treeOid} is a ${obj.type}, not a tree`);
    }
    const out: TreeEntry[] = [];
    const buf = obj.body;
    const oidBytes = this.objectFormat === "sha256" ? 32 : 20;
    let i = 0;
    while (i < buf.length) {
      const space = buf.indexOf(0x20, i);
      const mode = buf.toString("utf8", i, space);
      const nul = buf.indexOf(0x00, space + 1);
      const name = buf.toString("utf8", space + 1, nul);
      const oid = buf.toString("hex", nul + 1, nul + 1 + oidBytes);
      out.push({ mode, name, oid });
      i = nul + 1 + oidBytes;
    }
    return out;
  }

  // --- commit walking / history reads ------------------------------------

  parseCommit(oid: string): ParsedCommit {
    const obj = this.readObject(oid);
    if (obj.type !== "commit") {
      throw new Error(`memgit: ${oid} is a ${obj.type}, not a commit`);
    }
    const text = obj.body.toString("utf8");
    const sep = text.indexOf("\n\n");
    const header = sep === -1 ? text : text.slice(0, sep);
    const message = sep === -1 ? "" : text.slice(sep + 2);
    let tree = "";
    const parents: string[] = [];
    let author: CommitIdent = { name: "", email: "", when: 0, tz: "+0000" };
    let committer: CommitIdent = { name: "", email: "", when: 0, tz: "+0000" };
    for (const line of header.split("\n")) {
      if (line.startsWith("tree ")) {
        tree = line.slice(5).trim();
      } else if (line.startsWith("parent ")) {
        parents.push(line.slice(7).trim());
      } else if (line.startsWith("author ")) {
        author = parseIdent(line.slice(7));
      } else if (line.startsWith("committer ")) {
        committer = parseIdent(line.slice(10));
      }
    }
    return { tree, parents, message, author, committer };
  }

  commitParents(oid: string): string[] {
    return this.parseCommit(oid).parents;
  }

  /** All commits reachable from the given tips (inclusive). */
  private reachable(tips: readonly string[]): Set<string> {
    const seen = new Set<string>();
    const stack = [...tips];
    while (stack.length > 0) {
      const oid = stack.pop() as string;
      if (seen.has(oid)) {
        continue;
      }
      seen.add(oid);
      for (const p of this.commitParents(oid)) {
        stack.push(p);
      }
    }
    return seen;
  }

  isAncestor(ancestor: string, descendant: string): boolean {
    if (ancestor === descendant) {
      return true;
    }
    return this.reachable([descendant]).has(ancestor);
  }

  /** rev-list <ref> --count: commits reachable from ref (inclusive). */
  countReachable(ref: string): number {
    return this.reachable([ref]).size;
  }

  /** rev-list <from>..<to> --count: reachable from `to` but not from `from`. */
  revListCount(from: string, to: string): number {
    const fromSet = this.reachable([from]);
    let n = 0;
    for (const oid of this.reachable([to])) {
      if (!fromSet.has(oid)) {
        n += 1;
      }
    }
    return n;
  }

  /** Root commits (no parents) reachable from ref, deepest last (like git). */
  rootCommits(ref: string): string[] {
    return [...this.reachable([ref])].filter((oid) => this.commitParents(oid).length === 0);
  }

  /** Best common ancestor of a and b, or null when histories are unrelated. */
  mergeBase(a: string, b: string): string | null {
    const aAnc = this.reachable([a]);
    const common = [...this.reachable([b])].filter((oid) => aAnc.has(oid));
    if (common.length === 0) {
      return null;
    }
    // A merge base is a common ancestor that is not itself a strict ancestor of
    // another common ancestor (i.e. maximal in the ancestor order).
    const maximal = common.filter(
      (c) => !common.some((other) => other !== c && this.reachable(this.commitParents(other)).has(c)),
    );
    return maximal[0] ?? common[0];
  }

  // --- ref / path resolution --------------------------------------------

  /**
   * Resolve a rev expression to a commit oid, covering the forms soda uses:
   * HEAD, a branch name, a full oid, `<rev>^{commit}`, and `<rev>~N`. Returns
   * null when it does not name an existing commit.
   */
  resolveRevToCommit(rev: string): string | null {
    let expr = rev.trim();
    expr = expr.replace(/\^\{commit\}$/, "");

    let parentCount = 0;
    const parentMatch = expr.match(/(\^+)$/);
    if (parentMatch) {
      parentCount = parentMatch[1].length;
      expr = expr.slice(0, -parentCount);
    }

    let tilde = 0;
    const m = expr.match(/^(.*)~(\d+)$/);
    if (m) {
      expr = m[1];
      tilde = Number(m[2]);
    }

    let oid = this.resolveName(expr);
    if (!oid) {
      return null;
    }
    for (let i = 0; i < tilde; i += 1) {
      const parents = this.commitParents(oid);
      if (parents.length === 0) {
        return null;
      }
      oid = parents[0];
    }
    for (let i = 0; i < parentCount; i += 1) {
      const parents = this.commitParents(oid);
      if (parents.length === 0) {
        return null;
      }
      oid = parents[0];
    }
    const obj = this.objects.get(oid);
    return obj && obj.type === "commit" ? oid : null;
  }

  private resolveName(name: string): string | null {
    if (name === "HEAD") {
      return this.resolveHead();
    }
    if (this.refs.has(name)) {
      return this.refs.get(name) as string;
    }
    if (this.refs.has(`refs/heads/${name}`)) {
      return this.refs.get(`refs/heads/${name}`) as string;
    }
    if (this.refs.has(`refs/remotes/${name}`)) {
      return this.refs.get(`refs/remotes/${name}`) as string;
    }
    if (this.refs.has(`refs/tags/${name}`)) {
      return this.refs.get(`refs/tags/${name}`) as string;
    }
    if (this.isFullOid(name) && this.objects.has(name)) {
      return name;
    }
    return null;
  }

  /** Walk a slash path in a tree, returning the entry or null. */
  lookupPath(treeOid: string, repoRelPath: string): TreeEntry | null {
    const parts = repoRelPath.split("/");
    let currentTree = treeOid;
    for (let i = 0; i < parts.length; i += 1) {
      const entry = this.parseTree(currentTree).find((e) => e.name === parts[i]);
      if (!entry) {
        return null;
      }
      if (i === parts.length - 1) {
        return entry;
      }
      if (entry.mode !== "40000") {
        return null;
      }
      currentTree = entry.oid;
    }
    return null;
  }

  /** Blob oid at `<ref>:<path>`, or null when missing or not a blob. */
  lookupBlobAt(ref: string, repoRelPath: string): string | null {
    const commit = this.resolveRevToCommit(ref);
    if (!commit) {
      return null;
    }
    const entry = this.lookupPath(this.parseCommit(commit).tree, repoRelPath);
    return entry && entry.mode !== "40000" ? entry.oid : null;
  }

  /** Recursively list blob entries under a commit/tree's tree, full paths. */
  lsTreeRecursive(ref: string): Array<{ mode: string; oid: string; path: string }> {
    const commit = this.resolveRevToCommit(ref);
    const treeOid = commit ? this.parseCommit(commit).tree : ref;
    const out: Array<{ mode: string; oid: string; path: string }> = [];
    const walk = (tree: string, prefix: string): void => {
      for (const e of this.parseTree(tree)) {
        const full = prefix ? `${prefix}/${e.name}` : e.name;
        if (e.mode === "40000") {
          walk(e.oid, full);
        } else {
          out.push({ mode: e.mode, oid: e.oid, path: full });
        }
      }
    };
    walk(treeOid, "");
    out.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
    return out;
  }
}
