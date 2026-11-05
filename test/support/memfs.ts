// In-memory overlay filesystem for the e2e harness.
//
// This backs the hostFs seam (src/platform/hostFs.ts) during e2e tests so the
// per-test sandbox churn (worktree, .sd workspace, journal, temp HOME) never
// touches real disk. On Windows those syscalls dominated e2e wall-clock.
//
// Overlay contract: a path is served from memory only when it sits at or under
// a registered memory root. `mkdtempSync` registers each fresh sandbox dir as a
// root, so everything the harness creates under os.tmpdir() is in memory while
// stable real artifacts (dist/, node_modules/, fixtures) still read through real
// node:fs. This keeps the seam a true drop-in without a POSIX/Windows path
// rewrite.
import nodeFs from "node:fs";
import { Readable, Writable } from "node:stream";
import path from "node:path";
import { getHostFs, setHostFs } from "../../src/platform/hostFs.js";
import { isObjectOrNull, isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

type Kind = "file" | "dir" | "symlink";

interface Node {
  kind: Kind;
  content?: Buffer;
  target?: string;
  mode: number;
  mtimeMs: number;
  birthtimeMs: number;
  name: string;
}

interface MemoryReadableOptions {
  objectMode: false;
  highWaterMark?: number;
}

function isReadStreamEncoding(value: NonNullable<Parameters<typeof nodeFs.createReadStream>[1]>): value is BufferEncoding {
  return isRuntimeString(value);
}

function toKey(p: string): string {
  return path.resolve(p).replace(/\\/g, "/").toLowerCase();
}

function displayName(p: string): string {
  const base = path.basename(path.resolve(p));
  return base;
}

function parentOf(key: string): string {
  const idx = key.lastIndexOf("/");
  if (idx <= 0) {
    return key;
  }
  return key.slice(0, idx);
}

interface FsError extends Error {
  code: string;
  errno: number;
  syscall: string;
  path: string;
}

function lookupString(map: { [code: string]: string }, code: string): string | undefined {
  return map[code];
}

function lookupNumber(map: { [code: string]: number }, code: string): number | undefined {
  return map[code];
}

function fsError(code: string, syscall: string, p: string): FsError {
  const messages = {
    ENOENT: "no such file or directory",
    EEXIST: "file already exists",
    ENOTDIR: "not a directory",
    EISDIR: "illegal operation on a directory",
    ENOTEMPTY: "directory not empty",
    EINVAL: "invalid argument",
  };
  const errnos = {
    ENOENT: -4058,
    EEXIST: -4075,
    ENOTDIR: -4052,
    EISDIR: -4068,
    ENOTEMPTY: -4051,
    EINVAL: -4071,
  };
  const err = /* SAFETY: asserted as FsError. */ new Error(`${code}: ${lookupString(messages, code) ?? code}, ${syscall} '${p}'`) as FsError;
  err.code = code;
  err.errno = lookupNumber(errnos, code) ?? -1;
  err.syscall = syscall;
  err.path = p;
  return err;
}

function toBuffer<TUnparsed>(data: TUnparsed, encoding?: BufferEncoding): Buffer {
  if (Buffer.isBuffer(data)) {
    return Buffer.from(data);
  }
  if (data instanceof Uint8Array) {
    return Buffer.from(data);
  }
  return Buffer.from(String(data), encoding ?? "utf8");
}

function readEncoding<TUnparsed>(opts: TUnparsed): BufferEncoding | undefined {
  if (isRuntimeString(opts)) {
    return /* SAFETY: asserted as BufferEncoding. */ opts as BufferEncoding;
  }
  if (opts && isObjectOrNull(opts) && "encoding" in opts) {
    type AssertionContract = { encoding?: unknown };
const enc = (/* SAFETY: asserted as AssertionContract. */ opts as AssertionContract).encoding;
    return isRuntimeString(enc) ? (/* SAFETY: asserted as BufferEncoding. */ enc as BufferEncoding) : undefined;
  }
  return undefined;
}

type ResolveSymlinkResultContract = { key: string; node: Node };
class MemFsCore {
  private nodes = new Map<string, Node>();
  private roots = new Set<string>();
  private seq = 0;

  private isMemory(key: string): boolean {
    for (const root of this.roots) {
      if (key === root || key.startsWith(root + "/")) {
        return true;
      }
    }
    return false;
  }

  private dirNode(name: string): Node {
    const now = Date.now();
    return { kind: "dir", mode: 0o40777, mtimeMs: now, birthtimeMs: now, name };
  }

  private resolveSymlink(key: string, originalPath: string): ResolveSymlinkResultContract {
    let curKey = key;
    let curPath = originalPath;
    for (let i = 0; i < 40; i += 1) {
      const node = this.nodes.get(curKey);
      if (!node) {
        throw fsError("ENOENT", "stat", curPath);
      }
      if (node.kind !== "symlink") {
        return { key: curKey, node };
      }
      const target = node.target ?? "";
      const resolved = path.isAbsolute(target)
        ? target
        : path.join(path.dirname(curPath), target);
      curPath = resolved;
      curKey = toKey(resolved);
    }
    throw fsError("EINVAL", "stat", originalPath);
  }

  private ensureParentDir(key: string, syscall: string, p: string): void {
    const parent = parentOf(key);
    if (!this.isMemory(parent)) {
      return;
    }
    const node = this.nodes.get(parent);
    if (!node) {
      throw fsError("ENOENT", syscall, p);
    }
    if (node.kind !== "dir") {
      throw fsError("ENOTDIR", syscall, p);
    }
  }

  existsSync(p: nodeFs.PathLike): boolean {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return nodeFs.existsSync(p);
    }
    if (!this.nodes.has(key)) {
      return false;
    }
    try {
      this.resolveSymlink(key, String(p));
      return true;
    } catch {
      return false;
    }
  }

  readFileSync<TUnparsed>(p: nodeFs.PathOrFileDescriptor, opts?: TUnparsed): Buffer | string {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return nodeFs.readFileSync(/* SAFETY: asserted as nodeFs.PathOrFileDescriptor. */ p as nodeFs.PathOrFileDescriptor, /* SAFETY: asserted as never. */ opts as never);
    }
    const { node } = this.resolveSymlink(key, String(p));
    if (node.kind === "dir") {
      throw fsError("EISDIR", "read", String(p));
    }
    const enc = readEncoding(opts);
    const content = node.content ?? Buffer.alloc(0);
    return enc ? content.toString(enc) : Buffer.from(content);
  }

  createReadStream(
    p: nodeFs.PathLike,
    options?: Parameters<typeof nodeFs.createReadStream>[1],
  ): Readable {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return nodeFs.createReadStream(p, options);
    }
    const streamOptions = options === undefined
      ? undefined
      : isReadStreamEncoding(options) ? { encoding: options } : options;
    const { node } = this.resolveSymlink(key, String(p));
    if (node.kind === "dir") {
      throw fsError("EISDIR", "open", String(p));
    }
    const content = node.content ?? Buffer.alloc(0);
    const start = streamOptions?.start ?? 0;
    const end = streamOptions?.end;
    if (!Number.isInteger(start) || start < 0 ||
      (end !== undefined && (!Number.isInteger(end) || end < start))) {
      throw new RangeError(`invalid read stream range for '${String(p)}'`);
    }
    const bytes = content.subarray(start, end === undefined ? content.length : end + 1);
    const readableOptions: MemoryReadableOptions = { objectMode: false };
    if (streamOptions?.highWaterMark !== undefined) {
      readableOptions.highWaterMark = streamOptions.highWaterMark;
    }
    const stream = Readable.from([bytes], readableOptions);
    if (streamOptions?.encoding !== undefined && streamOptions.encoding !== null) {
      stream.setEncoding(streamOptions.encoding);
    }
    return stream;
  }

  writeFileSync<TUnparsed, TUnparsed1>(p: nodeFs.PathOrFileDescriptor, data: TUnparsed, opts?: TUnparsed1): void {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      nodeFs.writeFileSync(/* SAFETY: asserted as nodeFs.PathOrFileDescriptor. */ p as nodeFs.PathOrFileDescriptor, /* SAFETY: asserted as never. */ data as never, /* SAFETY: asserted as never. */ opts as never);
      return;
    }
    this.ensureParentDir(key, "open", String(p));
    const existing = this.nodes.get(key);
    if (existing && existing.kind === "dir") {
      throw fsError("EISDIR", "open", String(p));
    }
    const now = Date.now();
    type AssertionContract2 = { mode?: unknown };
const mode = opts && isObjectOrNull(opts) && "mode" in opts
      ? Number((/* SAFETY: asserted as AssertionContract2. */ opts as AssertionContract2).mode) || 0o100666
      : 0o100666;
    this.nodes.set(key, {
      kind: "file",
      content: toBuffer(data, readEncoding(opts)),
      mode,
      mtimeMs: now,
      birthtimeMs: existing?.birthtimeMs ?? now,
      name: displayName(String(p)),
    });
  }

  appendFileSync<TUnparsed, TUnparsed1>(p: nodeFs.PathOrFileDescriptor, data: TUnparsed, opts?: TUnparsed1): void {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      nodeFs.appendFileSync(/* SAFETY: asserted as nodeFs.PathOrFileDescriptor. */ p as nodeFs.PathOrFileDescriptor, /* SAFETY: asserted as never. */ data as never, /* SAFETY: asserted as never. */ opts as never);
      return;
    }
    const existing = this.nodes.get(key);
    if (!existing) {
      this.writeFileSync(p, data, opts);
      return;
    }
    if (existing.kind === "dir") {
      throw fsError("EISDIR", "open", String(p));
    }
    existing.content = Buffer.concat([existing.content ?? Buffer.alloc(0), toBuffer(data, readEncoding(opts))]);
    existing.mtimeMs = Date.now();
  }

  mkdirSync(p: nodeFs.PathLike, opts?: nodeFs.MakeDirectoryOptions | nodeFs.Mode): string | undefined {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return /* SAFETY: asserted as string | undefined. */ nodeFs.mkdirSync(p, /* SAFETY: asserted as never. */ opts as never) as string | undefined;
    }
    const recursive = isObjectOrNull(opts) && opts !== null && opts.recursive === true;
    const existing = this.nodes.get(key);
    if (existing) {
      if (existing.kind === "dir") {
        if (recursive) {
          return undefined;
        }
        throw fsError("EEXIST", "mkdir", String(p));
      }
      throw fsError("EEXIST", "mkdir", String(p));
    }
    if (!recursive) {
      this.ensureParentDir(key, "mkdir", String(p));
      this.nodes.set(key, this.dirNode(displayName(String(p))));
      return undefined;
    }
    const chain: Array<{ key: string; path: string }> = [];
    let curKey = key;
    let curPath = path.resolve(String(p));
    while (this.isMemory(curKey) && !this.nodes.has(curKey)) {
      chain.push({ key: curKey, path: curPath });
      const parentKey = parentOf(curKey);
      if (parentKey === curKey) {
        break;
      }
      curKey = parentKey;
      curPath = path.dirname(curPath);
    }
    // Match node: recursive mkdir must not create children under a file.
    if (this.isMemory(curKey)) {
      const ancestor = this.nodes.get(curKey);
      if (ancestor && ancestor.kind !== "dir") {
        throw fsError("ENOTDIR", "mkdir", String(p));
      }
    }
    let firstCreated: string | undefined;
    for (let i = chain.length - 1; i >= 0; i -= 1) {
      this.nodes.set(chain[i].key, this.dirNode(displayName(chain[i].path)));
      if (firstCreated === undefined) {
        firstCreated = chain[i].path;
      }
    }
    return firstCreated;
  }

  rmSync(p: nodeFs.PathLike, opts?: nodeFs.RmOptions): void {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      nodeFs.rmSync(p, opts);
      return;
    }
    const force = opts?.force === true;
    const recursive = opts?.recursive === true;
    const node = this.nodes.get(key);
    if (!node) {
      if (force) {
        return;
      }
      throw fsError("ENOENT", "unlink", String(p));
    }
    if (node.kind === "dir") {
      const children = this.childKeys(key);
      if (children.length > 0 && !recursive) {
        throw fsError("ENOTEMPTY", "rmdir", String(p));
      }
      for (const child of this.descendantKeys(key)) {
        this.nodes.delete(child);
      }
    }
    this.nodes.delete(key);
    this.roots.delete(key);
  }

  rmdirSync(p: nodeFs.PathLike): void {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      nodeFs.rmdirSync(p);
      return;
    }
    this.rmSync(p);
  }

  unlinkSync(p: nodeFs.PathLike): void {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      nodeFs.unlinkSync(p);
      return;
    }
    const node = this.nodes.get(key);
    if (!node) {
      throw fsError("ENOENT", "unlink", String(p));
    }
    if (node.kind === "dir") {
      throw fsError("EISDIR", "unlink", String(p));
    }
    this.nodes.delete(key);
  }

  private childKeys(dirKey: string): string[] {
    const out: string[] = [];
    const prefix = dirKey + "/";
    for (const k of this.nodes.keys()) {
      if (k.startsWith(prefix) && !k.slice(prefix.length).includes("/")) {
        out.push(k);
      }
    }
    return out;
  }

  private descendantKeys(dirKey: string): string[] {
    const out: string[] = [];
    const prefix = dirKey + "/";
    for (const k of this.nodes.keys()) {
      if (k.startsWith(prefix)) {
        out.push(k);
      }
    }
    return out;
  }

  readdirSync<TUnparsed>(p: nodeFs.PathLike, opts?: TUnparsed): string[] | nodeFs.Dirent[] {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return /* SAFETY: asserted as string[] | nodeFs.Dirent[]. */ nodeFs.readdirSync(p, /* SAFETY: asserted as never. */ opts as never) as string[] | nodeFs.Dirent[];
    }
    const { node, key: realKey } = this.resolveSymlink(key, String(p));
    if (node.kind !== "dir") {
      throw fsError("ENOTDIR", "scandir", String(p));
    }
    const children = this.childKeys(realKey)
      .map((k) => this.nodes.get(k)!)
      .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    type AssertionContract3 = { withFileTypes?: boolean };
const withFileTypes = isObjectOrNull(opts) && opts !== null && (/* SAFETY: asserted as AssertionContract3. */ opts as AssertionContract3).withFileTypes === true;
    if (!withFileTypes) {
      return children.map((c) => c.name);
    }
    return children.map((c) => this.makeDirent(c));
  }

  private makeDirent(node: Node): nodeFs.Dirent {
    return /* SAFETY: asserted as nodeFs.Dirent. */ {
      name: node.name,
      isFile: () => node.kind === "file",
      isDirectory: () => node.kind === "dir",
      isSymbolicLink: () => node.kind === "symlink",
      isBlockDevice: () => false,
      isCharacterDevice: () => false,
      isFIFO: () => false,
      isSocket: () => false,
      parentPath: "",
      path: "",
    } as nodeFs.Dirent;
  }

  private makeStats(node: Node): nodeFs.Stats {
    const size = node.content ? node.content.length : node.kind === "symlink" ? (node.target ?? "").length : 0;
    const date = new Date(node.mtimeMs);
    const birth = new Date(node.birthtimeMs);
    return /* SAFETY: asserted as nodeFs.Stats. */ {
      isFile: () => node.kind === "file",
      isDirectory: () => node.kind === "dir",
      isSymbolicLink: () => node.kind === "symlink",
      isBlockDevice: () => false,
      isCharacterDevice: () => false,
      isFIFO: () => false,
      isSocket: () => false,
      size,
      mode: node.mode,
      mtime: date,
      mtimeMs: node.mtimeMs,
      ctime: date,
      ctimeMs: node.mtimeMs,
      atime: date,
      atimeMs: node.mtimeMs,
      birthtime: birth,
      birthtimeMs: node.birthtimeMs,
      dev: 0,
      ino: 0,
      nlink: 1,
      uid: 0,
      gid: 0,
      rdev: 0,
      blksize: 4096,
      blocks: Math.ceil(size / 512),
    } as nodeFs.Stats;
  }

  statSync<TUnparsed>(p: nodeFs.PathLike, opts?: TUnparsed): nodeFs.Stats {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return /* SAFETY: asserted as nodeFs.Stats. */ nodeFs.statSync(p, /* SAFETY: asserted as never. */ opts as never) as nodeFs.Stats;
    }
    const { node } = this.resolveSymlink(key, String(p));
    return this.makeStats(node);
  }

  lstatSync<TUnparsed>(p: nodeFs.PathLike, opts?: TUnparsed): nodeFs.Stats {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return /* SAFETY: asserted as nodeFs.Stats. */ nodeFs.lstatSync(p, /* SAFETY: asserted as never. */ opts as never) as nodeFs.Stats;
    }
    const node = this.nodes.get(key);
    if (!node) {
      if (this.roots.has(key)) {
        process.stderr.write(`MEMFS-DEBUG lstat missing but is root: ${key}\n`);
      }
      throw fsError("ENOENT", "lstat", String(p));
    }
    return this.makeStats(node);
  }

  chmodSync(p: nodeFs.PathLike, mode: nodeFs.Mode): void {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      nodeFs.chmodSync(p, mode);
      return;
    }
    const node = this.nodes.get(key);
    if (!node) {
      throw fsError("ENOENT", "chmod", String(p));
    }
    node.mode = Number(mode);
  }

  utimesSync(p: nodeFs.PathLike, _atime: nodeFs.TimeLike, mtime: nodeFs.TimeLike): void {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      nodeFs.utimesSync(p, _atime, mtime);
      return;
    }
    const node = this.nodes.get(key);
    if (!node) {
      throw fsError("ENOENT", "utime", String(p));
    }
    node.mtimeMs = mtime instanceof Date ? mtime.getTime() : Number(mtime) * 1000;
  }

  realpathSync<TUnparsed>(p: nodeFs.PathLike, opts?: TUnparsed): string {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return /* SAFETY: asserted as string. */ nodeFs.realpathSync(p, /* SAFETY: asserted as never. */ opts as never) as string;
    }
    if (!this.nodes.has(key)) {
      throw fsError("ENOENT", "realpath", String(p));
    }
    return path.resolve(String(p));
  }

  mkdtempSync<TUnparsed>(prefix: nodeFs.PathLike, opts?: TUnparsed): string {
    const base = String(prefix);
    const parentKey = toKey(path.dirname(base + "x"));
    // A mkdtemp under a real dir (e.g. os.tmpdir()) becomes a new memory root so
    // all sandbox IO beneath it is served from memory.
    if (!this.isMemory(parentKey) && nodeFs.existsSync(path.dirname(base + "x")) === false) {
      // parent does not exist on disk either; still create a memory root.
    }
    this.seq += 1;
    const suffix = `${process.pid.toString(36)}${this.seq.toString(36)}${Math.random().toString(36).slice(2, 8)}`;
    const full = base + suffix;
    const key = toKey(full);
    this.roots.add(key);
    this.nodes.set(key, this.dirNode(displayName(full)));
    const enc = readEncoding(opts);
    return enc && enc !== "utf8" ? Buffer.from(full).toString(enc) : full;
  }

  symlinkSync(target: nodeFs.PathLike, linkPath: nodeFs.PathLike): void {
    const key = toKey(String(linkPath));
    if (!this.isMemory(key)) {
      nodeFs.symlinkSync(target, linkPath);
      return;
    }
    this.ensureParentDir(key, "symlink", String(linkPath));
    if (this.nodes.has(key)) {
      throw fsError("EEXIST", "symlink", String(linkPath));
    }
    const now = Date.now();
    this.nodes.set(key, {
      kind: "symlink",
      target: String(target),
      mode: 0o120777,
      mtimeMs: now,
      birthtimeMs: now,
      name: displayName(String(linkPath)),
    });
  }

  readlinkSync<TUnparsed>(p: nodeFs.PathLike, opts?: TUnparsed): string {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return /* SAFETY: asserted as string. */ nodeFs.readlinkSync(p, /* SAFETY: asserted as never. */ opts as never) as string;
    }
    const node = this.nodes.get(key);
    if (!node) {
      throw fsError("ENOENT", "readlink", String(p));
    }
    if (node.kind !== "symlink") {
      throw fsError("EINVAL", "readlink", String(p));
    }
    return node.target ?? "";
  }

  copyFileSync(src: nodeFs.PathLike, dest: nodeFs.PathLike): void {
    const destKey = toKey(String(dest));
    const srcKey = toKey(String(src));
    if (!this.isMemory(destKey) && !this.isMemory(srcKey)) {
      nodeFs.copyFileSync(src, dest);
      return;
    }
    const data = this.isMemory(srcKey)
      ? (/* SAFETY: asserted as Buffer. */ this.readFileSync(String(src)) as Buffer)
      : nodeFs.readFileSync(src);
    if (this.isMemory(destKey)) {
      this.writeFileSync(String(dest), data);
    } else {
      nodeFs.writeFileSync(dest, data);
    }
  }

  cpSync(src: nodeFs.PathLike, dest: nodeFs.PathLike, opts?: nodeFs.CopySyncOptions): void {
    const srcKey = toKey(String(src));
    const destKey = toKey(String(dest));
    if (!this.isMemory(srcKey) && !this.isMemory(destKey)) {
      nodeFs.cpSync(/* SAFETY: asserted as string. */ src as string, /* SAFETY: asserted as string. */ dest as string, opts);
      return;
    }
    this.copyRecursive(String(src), String(dest));
  }

  private copyRecursive(src: string, dest: string): void {
    const srcKey = toKey(src);
    const isMemSrc = this.isMemory(srcKey);
    const st = isMemSrc ? this.lstatSync(src) : nodeFs.lstatSync(src);
    if (st.isSymbolicLink()) {
      const target = isMemSrc ? this.readlinkSync(src) : nodeFs.readlinkSync(src);
      this.symlinkSync(target, dest);
      return;
    }
    if (st.isDirectory()) {
      this.mkdirSync(dest, { recursive: true });
      const entries = isMemSrc
        ? (/* SAFETY: asserted as string[]. */ this.readdirSync(src) as string[])
        : (/* SAFETY: asserted as string[]. */ nodeFs.readdirSync(src) as string[]);
      for (const entry of entries) {
        this.copyRecursive(path.join(src, entry), path.join(dest, entry));
      }
      return;
    }
    this.copyFileSync(src, dest);
  }

  renameSync(from: nodeFs.PathLike, to: nodeFs.PathLike): void {
    const fromKey = toKey(String(from));
    const toKeyStr = toKey(String(to));
    if (!this.isMemory(fromKey) && !this.isMemory(toKeyStr)) {
      nodeFs.renameSync(from, to);
      return;
    }
    if (this.isMemory(fromKey) && this.isMemory(toKeyStr)) {
      const node = this.nodes.get(fromKey);
      if (!node) {
        throw fsError("ENOENT", "rename", String(from));
      }
      const descendants = node.kind === "dir" ? this.descendantKeys(fromKey) : [];
      // Remove any existing destination subtree first.
      if (this.nodes.has(toKeyStr)) {
        for (const d of this.descendantKeys(toKeyStr)) {
          this.nodes.delete(d);
        }
        this.nodes.delete(toKeyStr);
      }
      this.nodes.delete(fromKey);
      node.name = displayName(String(to));
      this.nodes.set(toKeyStr, node);
      for (const d of descendants) {
        const moved = this.nodes.get(d)!;
        this.nodes.delete(d);
        this.nodes.set(toKeyStr + d.slice(fromKey.length), moved);
      }
      return;
    }
    // Cross-boundary rename: copy then delete the source.
    this.copyRecursive(String(from), String(to));
    if (this.isMemory(fromKey)) {
      this.rmSync(String(from), { recursive: true, force: true });
    } else {
      nodeFs.rmSync(from, { recursive: true, force: true });
    }
  }

  createWriteStream(p: nodeFs.PathLike): nodeFs.WriteStream {
    const key = toKey(String(p));
    if (!this.isMemory(key)) {
      return nodeFs.createWriteStream(/* SAFETY: asserted as string. */ p as string);
    }
    const chunks: Buffer[] = [];
    const writeFile = (target: string, data: Buffer): void => this.writeFileSync(target, data);
    const writable = new Writable({
      write(chunk, _enc, cb): void {
        chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
        cb();
      },
      final(cb): void {
        writeFile(String(p), Buffer.concat(chunks));
        cb();
      },
    });
    return /* SAFETY: asserted as nodeFs.WriteStream. */ writable as nodeFs.WriteStream;
  }

  // Async callback surface. Third-party libraries such as proper-lockfile take a
  // custom `fs` and call the graceful-fs async forms; these delegate to the sync
  // implementations above so lock files under a memory root stay in memory.
  mkdir<TUnparsed, TUnparsed1>(p: nodeFs.PathLike, a?: TUnparsed, b?: TUnparsed1): void {
    const cb = /* SAFETY: asserted as (err: Error | null) => void. */ (isRuntimeFunction(a) ? a : b) as (err: Error | null) => void;
    const opts = isRuntimeFunction(a) ? undefined : (/* SAFETY: asserted as nodeFs.MakeDirectoryOptions. */ a as nodeFs.MakeDirectoryOptions);
    try {
      this.mkdirSync(p, opts);
      cb(null);
    } catch (err) {
      cb(/* SAFETY: asserted as Error. */ err as Error);
    }
  }

  rmdir(p: nodeFs.PathLike, cb: (err: Error | null) => void): void {
    try {
      this.rmdirSync(p);
      cb(null);
    } catch (err) {
      cb(/* SAFETY: asserted as Error. */ err as Error);
    }
  }

  realpath<TUnparsed, TUnparsed1>(p: nodeFs.PathLike, a?: TUnparsed, b?: TUnparsed1): void {
    const cb = /* SAFETY: asserted as (err: Error | null, resolved?: string) => void. */ (isRuntimeFunction(a) ? a : b) as (err: Error | null, resolved?: string) => void;
    try {
      cb(null, this.realpathSync(p));
    } catch (err) {
      cb(/* SAFETY: asserted as Error. */ err as Error);
    }
  }

  stat<TUnparsed, TUnparsed1>(p: nodeFs.PathLike, a?: TUnparsed, b?: TUnparsed1): void {
    const cb = /* SAFETY: asserted as (err: Error | null, stats?: nodeFs.Stats) => void. */ (isRuntimeFunction(a) ? a : b) as (err: Error | null, stats?: nodeFs.Stats) => void;
    try {
      cb(null, this.statSync(p));
    } catch (err) {
      cb(/* SAFETY: asserted as Error. */ err as Error);
    }
  }

  lstat<TUnparsed, TUnparsed1>(p: nodeFs.PathLike, a?: TUnparsed, b?: TUnparsed1): void {
    const cb = /* SAFETY: asserted as (err: Error | null, stats?: nodeFs.Stats) => void. */ (isRuntimeFunction(a) ? a : b) as (err: Error | null, stats?: nodeFs.Stats) => void;
    try {
      cb(null, this.lstatSync(p));
    } catch (err) {
      cb(/* SAFETY: asserted as Error. */ err as Error);
    }
  }

  utimes<TUnparsed, TUnparsed1>(p: nodeFs.PathLike, _atime: TUnparsed, mtime: TUnparsed1, cb: (err: Error | null) => void): void {
    try {
      const key = toKey(String(p));
      if (this.isMemory(key)) {
        const node = this.nodes.get(key);
        if (!node) {
          throw fsError("ENOENT", "utime", String(p));
        }
        const ms = mtime instanceof Date ? mtime.getTime() : Number(mtime) * 1000;
        node.mtimeMs = ms;
      } else {
        nodeFs.utimesSync(p, /* SAFETY: asserted as number. */ _atime as number, /* SAFETY: asserted as number. */ mtime as number);
      }
      cb(null);
    } catch (err) {
      cb(/* SAFETY: asserted as Error. */ err as Error);
    }
  }

  unlink(p: nodeFs.PathLike, cb: (err: Error | null) => void): void {
    try {
      this.unlinkSync(p);
      cb(null);
    } catch (err) {
      cb(/* SAFETY: asserted as Error. */ err as Error);
    }
  }
}

/**
 * Build a hostFs-compatible in-memory overlay. Own methods handle memory-rooted
 * paths; any other property (e.g. `constants`) delegates to real node:fs so the
 * seam stays a faithful drop-in.
 */
export function createMemFs(): typeof nodeFs {
  const core = new MemFsCore();
  const facade: typeof nodeFs = /* SAFETY: MemFsCore is a hostFs overlay; missing node:fs members delegate through the proxy. */ new Proxy(core, {
    get(target, prop, _receiver) {
      const own = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
      if (own !== undefined) {
        return isRuntimeFunction(own) ? Function.prototype.bind.call(own, target) : own;
      }
      const fallback = nodeFs[/* SAFETY: asserted as keyof typeof nodeFs. */ prop as keyof typeof nodeFs];
      return isRuntimeFunction(fallback) ? Function.prototype.bind.call(fallback, nodeFs) : fallback;
    },
  }) as never;
  return facade;
}

/**
 * Install MemFs on the hostFs seam for unit/component files that do not import
 * TestRepo. Returns a restore function that puts the prior backend back.
 *
 * Call once at module scope for a whole file, or around a single case when the
 * file must also exercise real disk. Prefer hostFs `fs` for all sandbox IO after
 * install so product code and fixtures share one view.
 */
export function installMemFs(): () => void {
  const previous = getHostFs();
  setHostFs(createMemFs());
  return () => {
    setHostFs(previous === nodeFs ? null : previous);
  };
}
