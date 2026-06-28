// In-memory git repository model for MemoryPal: an object store, refs, and a
// flat index, plus the tree read/write that submit relies on. Everything here
// stays byte-faithful to git (see objects.ts) so oids round-trip with a real
// repo. No subprocess, no disk: objects and refs live in maps.

import { buildTree, hashObject, type GitObjectType, type TreeEntry } from "./objects.js";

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

interface TreeNode {
  files: Map<string, { mode: string; oid: string }>;
  dirs: Map<string, TreeNode>;
}

function emptyNode(): TreeNode {
  return { files: new Map(), dirs: new Map() };
}

export class MemGitRepo {
  private readonly objects = new Map<string, StoredObject>();
  /** Loose/packed refs: full refname -> oid. */
  private readonly refs = new Map<string, string>();
  /** HEAD is either a symref ("ref: refs/heads/x") or a detached oid. */
  private head = "ref: refs/heads/main";
  /** The flat staging index, path -> entry. */
  private index = new Map<string, IndexEntry>();

  // --- object store -------------------------------------------------------

  writeObject(type: GitObjectType, body: Buffer): string {
    const { oid, stored } = hashObject(type, body);
    this.objects.set(oid, { type, body });
    void stored;
    return oid;
  }

  hasObject(oid: string): boolean {
    return this.objects.has(oid);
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
    this.readTreeInto(treeOid, "");
  }

  private readTreeInto(treeOid: string, prefix: string): void {
    for (const e of this.parseTree(treeOid)) {
      const full = prefix ? `${prefix}/${e.name}` : e.name;
      if (e.mode === "40000") {
        this.readTreeInto(e.oid, full);
      } else {
        this.index.set(full, { mode: e.mode, oid: e.oid, path: full });
      }
    }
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
    const root = emptyNode();
    for (const entry of this.index.values()) {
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

  private writeNode(node: TreeNode): string {
    const entries: TreeEntry[] = [];
    for (const [name, f] of node.files) {
      entries.push({ mode: f.mode, name, oid: f.oid });
    }
    for (const [name, dir] of node.dirs) {
      entries.push({ mode: "40000", name, oid: this.writeNode(dir) });
    }
    const { oid, body } = buildTree(entries);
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
    let i = 0;
    while (i < buf.length) {
      const space = buf.indexOf(0x20, i);
      const mode = buf.toString("utf8", i, space);
      const nul = buf.indexOf(0x00, space + 1);
      const name = buf.toString("utf8", space + 1, nul);
      const oid = buf.toString("hex", nul + 1, nul + 21);
      out.push({ mode, name, oid });
      i = nul + 21;
    }
    return out;
  }
}
