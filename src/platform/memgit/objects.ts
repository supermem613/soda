// Git object hashing for the in-memory git core (MemoryPal). The git object
// format is fixed and stable: an object is `<type> <len>\0<body>` and its id is
// the repo's configured object-format hash. Producing byte-identical bodies yields ids byte-identical
// to `git hash-object`, so the in-memory core stays a faithful stand-in for the
// stable plumbing subset (blobs, trees, commits) without spawning git.

import { createHash } from "node:crypto";

export type GitObjectType = "blob" | "tree" | "commit" | "tag";
export type ObjectFormat = "sha1" | "sha256";

/** Wrap a body in the git object envelope and return its oid + stored bytes. */
export function hashObject(
  type: GitObjectType,
  body: Buffer,
  objectFormat: ObjectFormat = "sha1",
): { oid: string; stored: Buffer } {
  const header = Buffer.from(`${type} ${body.length}\0`, "utf8");
  const stored = Buffer.concat([header, body]);
  const oid = createHash(objectFormat === "sha256" ? "sha256" : "sha1").update(stored).digest("hex");
  return { oid, stored };
}

export function hashBlob(content: Buffer, objectFormat: ObjectFormat = "sha1"): string {
  return hashObject("blob", content, objectFormat).oid;
}

export interface TreeEntry {
  /** Octal mode string: 100644, 100755, 120000 (symlink), or 40000 (dir). */
  mode: string;
  name: string;
  /** Hex oid of the entry's object. */
  oid: string;
}

/**
 * Build a git tree object body and oid. git orders tree entries by name as raw
 * bytes, but a directory (mode 40000) sorts as if its name had a trailing '/'.
 * Each entry is `<mode> <name>\0` followed by the raw oid bytes.
 */
export function buildTree(entries: TreeEntry[], objectFormat: ObjectFormat = "sha1"): { oid: string; body: Buffer } {
  const sortKey = (e: TreeEntry): Buffer =>
    Buffer.from(e.mode === "40000" ? `${e.name}/` : e.name, "utf8");
  const sorted = [...entries].sort((a, b) => Buffer.compare(sortKey(a), sortKey(b)));
  const parts: Buffer[] = [];
  for (const e of sorted) {
    parts.push(Buffer.from(`${e.mode} ${e.name}\0`, "utf8"));
    parts.push(Buffer.from(e.oid, "hex"));
  }
  const body = Buffer.concat(parts);
  return { oid: hashObject("tree", body, objectFormat).oid, body };
}

export interface CommitIdentity {
  name: string;
  email: string;
  /** Unix seconds. */
  when: number;
  /** Timezone like "+0000" or "-0500". */
  tz: string;
}

export interface CommitInput {
  tree: string;
  parents: string[];
  author: CommitIdentity;
  committer: CommitIdentity;
  message: string;
}

function identityLine(id: CommitIdentity): string {
  return `${id.name} <${id.email}> ${id.when} ${id.tz}`;
}

/**
 * Build a git commit object body and oid. Header lines are `tree`, one `parent`
 * per parent in order, `author`, `committer`, a blank line, then the message
 * verbatim. This matches `git commit-tree` byte for byte for a given identity.
 */
export function buildCommit(input: CommitInput, objectFormat: ObjectFormat = "sha1"): { oid: string; body: Buffer } {
  const lines: string[] = [`tree ${input.tree}`];
  for (const p of input.parents) {
    lines.push(`parent ${p}`);
  }
  lines.push(`author ${identityLine(input.author)}`);
  lines.push(`committer ${identityLine(input.committer)}`);
  lines.push("");
  lines.push(input.message);
  const body = Buffer.from(lines.join("\n"), "utf8");
  return { oid: hashObject("commit", body, objectFormat).oid, body };
}
