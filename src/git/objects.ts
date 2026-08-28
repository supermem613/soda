// Git object hashing for the in-memory git core (MemoryPal).

import { createHash } from "node:crypto";

export type GitObjectType = "blob" | "tree" | "commit" | "tag";
export type ObjectFormat = "sha1" | "sha256";

/** Wrap a body in the git object envelope and return its oid + stored bytes. */
type HashObjectResultContract = { oid: string; stored: Buffer };
export function hashObject(
  type: GitObjectType,
  body: Buffer,
  objectFormat: ObjectFormat = "sha1",
): HashObjectResultContract {
  const header = Buffer.from(`${type} ${body.length}\0`, "utf8");
  const stored = Buffer.concat([header, body]);
  const oid = createHash(objectFormat === "sha256" ? "sha256" : "sha1").update(stored).digest("hex");
  return { oid, stored };
}

export function hashBlob(content: Buffer, objectFormat: ObjectFormat = "sha1"): string {
  return hashObject("blob", content, objectFormat).oid;
}

export interface TreeEntry {
  mode: string;
  name: string;
  oid: string;
}

type BuildTreeResultContract = { oid: string; body: Buffer };
export function buildTree(entries: TreeEntry[], objectFormat: ObjectFormat = "sha1"): BuildTreeResultContract {
  const sortKey = (e: TreeEntry): Buffer => Buffer.from(e.mode === "40000" ? `${e.name}/` : e.name, "utf8");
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
  when: number;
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

type BuildCommitResultContract = { oid: string; body: Buffer };
export function buildCommit(input: CommitInput, objectFormat: ObjectFormat = "sha1"): BuildCommitResultContract {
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
