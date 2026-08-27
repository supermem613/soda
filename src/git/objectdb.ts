import { fs } from "../platform/hostFs.js";
import path from "node:path";
import zlib from "node:zlib";
import type { GitObjectType } from "./objects.js";

export interface LooseObject {
  type: GitObjectType;
  body: Buffer;
}

/** Read and inflate a loose object from a git dir, or null when absent. */
export function readLoose(gitDir: string, oid: string): LooseObject | null {
  const file = path.join(gitDir, "objects", oid.slice(0, 2), oid.slice(2));
  if (!fs.existsSync(file)) {
    return null;
  }
  const stored = zlib.inflateSync(fs.readFileSync(file));
  const nul = stored.indexOf(0);
  const header = stored.toString("utf8", 0, nul);
  const sp = header.indexOf(" ");
  const type = /* SAFETY: asserted as GitObjectType. */ header.slice(0, sp) as GitObjectType;
  return { type, body: stored.subarray(nul + 1) };
}

/** Write a loose object into a git dir if not already present. */
export function writeLoose(gitDir: string, oid: string, type: GitObjectType, body: Buffer): void {
  const dir = path.join(gitDir, "objects", oid.slice(0, 2));
  const file = path.join(dir, oid.slice(2));
  if (fs.existsSync(file)) {
    return;
  }
  const stored = Buffer.concat([Buffer.from(`${type} ${body.length}\0`, "utf8"), body]);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(file, zlib.deflateSync(stored));
}

/** Resolve a single ref (loose file, then packed-refs) to an oid, or null. */
export function readRef(gitDir: string, refname: string): string | null {
  const file = path.join(gitDir, refname);
  if (fs.existsSync(file)) {
    const raw = fs.readFileSync(file, "utf8").trim();
    if (raw.startsWith("ref: ")) {
      return readRef(gitDir, raw.slice(5).trim());
    }
    return /^[0-9a-f]{40}$/.test(raw) ? raw : null;
  }
  const packed = path.join(gitDir, "packed-refs");
  if (fs.existsSync(packed)) {
    for (const line of fs.readFileSync(packed, "utf8").split("\n")) {
      const m = line.match(/^([0-9a-f]{40}) (.+)$/);
      if (m && m[2] === refname) {
        return m[1];
      }
    }
  }
  return null;
}

/** All refs in a git dir (loose files under refs/ plus packed-refs). */
export function listRefs(gitDir: string): Map<string, string> {
  const out = new Map<string, string>();
  const packed = path.join(gitDir, "packed-refs");
  if (fs.existsSync(packed)) {
    for (const line of fs.readFileSync(packed, "utf8").split("\n")) {
      const m = line.match(/^([0-9a-f]{40}) (.+)$/);
      if (m) {
        out.set(m[2], m[1]);
      }
    }
  }
  const refsRoot = path.join(gitDir, "refs");
  const walk = (dir: string, prefix: string): void => {
    if (!fs.existsSync(dir)) {
      return;
    }
    for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
      const child = path.join(dir, ent.name);
      const name = `${prefix}/${ent.name}`;
      if (ent.isDirectory()) {
        walk(child, name);
      } else {
        const raw = fs.readFileSync(child, "utf8").trim();
        if (/^[0-9a-f]{40}$/.test(raw)) {
          out.set(name, raw);
        }
      }
    }
  };
  walk(refsRoot, "refs");
  return out;
}

/** Write a loose ref file in a git dir. */
export function writeRef(gitDir: string, refname: string, oid: string): void {
  const file = path.join(gitDir, refname);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, `${oid}\n`);
}
