import path from "node:path";
import { fs, isRealHostFs } from "../platform/hostFs.js";

const SNIFF_BYTES = 8192;

/**
 * Classify a file as "text" or "binary" by sniffing its on-disk bytes, falling
 * back to a known binary-extension set when the file can't be read.
 *
 * This lived in the now-removed `sd edit` command. It is shared by
 * auto-discovery, pack, and undo, so it is a standalone helper rather than a
 * command-coupled export.
 */
export function detectFileType(absPath: string): string {
  try {
    return isBinary(readSniffWindow(absPath)) ? "binary" : "text";
  } catch {
    return guessTypeByExtension(absPath);
  }
}

/**
 * Read only the leading bytes `isBinary` actually inspects.
 *
 * Reading the whole file to look at its first 8KB makes classification cost
 * scale with file size, which is pure waste on large blobs.
 *
 * INVARIANT: the descriptor path is taken only for the real node fs. A test
 * backend can inherit node's own `openSync`/`readSync` while storing contents
 * virtually, so probing for those functions does not prove a descriptor read
 * would see the file; identity against the real fs does. Both branches must
 * hand `isBinary` the same leading bytes, so a file's classification must never
 * depend on which branch ran.
 */
function readSniffWindow(absPath: string): Buffer {
  if (!isRealHostFs()) {
    return /* SAFETY: asserted as Buffer. */ fs.readFileSync(absPath) as Buffer;
  }
  const fd = fs.openSync(absPath, "r");
  try {
    const buf = Buffer.alloc(SNIFF_BYTES);
    const read = fs.readSync(fd, buf, 0, SNIFF_BYTES, 0);
    return buf.subarray(0, read);
  } finally {
    fs.closeSync(fd);
  }
}

/**
 * Type a file by extension alone, without touching its bytes. Used on the
 * auto-discovery fast path where reading every file in a very large batch is
 * the dominant cost. It is a guess: a binary file with a text-ish or missing
 * extension is reported "text". Any consumer that must be correct (e.g. pack)
 * re-derives the true type from disk with detectFileType.
 */
export function guessTypeByExtension(absPath: string): string {
  const ext = path.extname(absPath).toLowerCase();
  return BINARY_EXT.has(ext) ? "binary" : "text";
}

/**
 * On-disk type used when opening a file: "symlink" for a symlink, else the
 * content-sniffed "text"/"binary". Falls back to "text" when the path cannot be
 * stat'd. This is the exact classification auto-discovery records for a small
 * change set and that pack re-derives before writing a facet.
 */
export function resolveFileType(absPath: string): string {
  try {
    // Never dereference a symlink to sniff its target's bytes. soda treats a
    // symlink as its own type and refuses to round-trip it (use git directly);
    // classifying it here keeps it from being reported and packed as text.
    if (fs.lstatSync(absPath).isSymbolicLink()) {
      return "symlink";
    }
    return detectFileType(absPath);
  } catch {
    return "text";
  }
}

const BINARY_EXT = new Set([
  ".png",
  ".jpg",
  ".jpeg",
  ".gif",
  ".bmp",
  ".ico",
  ".tif",
  ".tiff",
  ".webp",
  ".pdf",
  ".zip",
  ".tar",
  ".gz",
  ".7z",
  ".rar",
  ".exe",
  ".dll",
  ".so",
  ".dylib",
  ".lib",
  ".obj",
  ".o",
  ".class",
  ".jar",
  ".wasm",
  ".mp3",
  ".mp4",
  ".mov",
  ".avi",
  ".webm",
  ".woff",
  ".woff2",
  ".ttf",
  ".otf",
  ".eot",
  ".dpk",
]);

/**
 * Cheap binary sniffer: NUL byte in first 8KB → binary. Same heuristic
 * git uses internally.
 */
export function isBinary(buf: Buffer): boolean {
  const limit = Math.min(buf.length, SNIFF_BYTES);
  for (let i = 0; i < limit; i++) {
    if (buf[i] === 0) {
      return true;
    }
  }
  return false;
}
