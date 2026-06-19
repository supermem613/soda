import path from "node:path";
import fs from "node:fs";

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
    const ext = path.extname(absPath).toLowerCase();
    if (BINARY_EXT.has(ext)) {
      return "binary";
    }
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
