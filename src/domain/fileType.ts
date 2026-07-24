import path from "node:path";
import { fs } from "../platform/hostFs.js";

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
    const buf = fs.readFileSync(absPath);
    return isBinary(buf) ? "binary" : "text";
  } catch {
    return guessTypeByExtension(absPath);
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
function isBinary(buf: Buffer): boolean {
  const limit = Math.min(buf.length, 8192);
  for (let i = 0; i < limit; i++) {
    if (buf[i] === 0) {
      return true;
    }
  }
  return false;
}
