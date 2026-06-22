import fs from "node:fs";
import yauzl from "yauzl";
import yazl from "yazl";
import { SodaError } from "../errors.js";

/**
 * Thin async wrappers around yauzl (read) and yazl (write) for .dpk
 * archives. Buffer-backed entries are held in memory (small/synthesized
 * facets); file-backed entries stream from disk via yazl's addFile so a
 * large facet never materializes as a full Buffer in this process.
 *
 * Invariants:
 *  - Entry names are returned exactly as stored. No path resolution,
 *    no slash flipping. Caller decides what each name means.
 *  - readArchive returns a Map preserving insertion order so callers
 *    that need manifest-order iteration can iterate it directly.
 *  - writeArchive emits entries in the order given so seqno-sorted
 *    records produce a deterministic on-disk layout.
 */

/**
 * A DPK entry to write. Either buffer-backed (synthesized or small facets held
 * in memory) or file-backed (`sourcePath` streamed from disk so a large facet
 * never materializes as a full Buffer in memory).
 */
export type DpkEntry =
  | { name: string; data: Buffer }
  | { name: string; sourcePath: string };

export async function readArchive(path: string): Promise<Map<string, Buffer>> {
  return new Promise((resolve, reject) => {
    yauzl.open(path, { lazyEntries: true, autoClose: true }, (err, zip) => {
      if (err || !zip) {
        reject(new SodaError({ sdMessage: `soda: cannot open ${path}: ${(err ?? new Error("zip open returned null")).message}` }));
        return;
      }
      const out = new Map<string, Buffer>();
      zip.readEntry();
      zip.on("entry", (entry: yauzl.Entry) => {
        if (entry.fileName.endsWith("/")) {
          zip.readEntry();
          return;
        }
        zip.openReadStream(entry, (entryErr, stream) => {
          if (entryErr || !stream) {
            reject(new SodaError({ sdMessage: `soda: cannot read entry "${entry.fileName}" in ${path}: ${(entryErr ?? new Error("stream is null")).message}` }));
            return;
          }
          const chunks: Buffer[] = [];
          stream.on("data", (chunk: Buffer) => chunks.push(chunk));
          stream.on("end", () => {
            out.set(entry.fileName, Buffer.concat(chunks));
            zip.readEntry();
          });
          stream.on("error", (streamErr: Error) => {
            reject(new SodaError({ sdMessage: `soda: stream error in ${path}: ${streamErr.message}` }));
          });
        });
      });
      zip.on("end", () => resolve(out));
      zip.on("error", (zipErr: Error) => {
        reject(new SodaError({ sdMessage: `soda: zip error in ${path}: ${zipErr.message}` }));
      });
    });
  });
}

export async function writeArchive(path: string, entries: DpkEntry[]): Promise<void> {
  return new Promise((resolve, reject) => {
    const zip = new yazl.ZipFile();
    const out = fs.createWriteStream(path);
    out.on("error", (err: Error) => reject(new SodaError({ sdMessage: `soda: cannot write ${path}: ${err.message}` })));
    out.on("close", () => resolve());
    zip.outputStream.on("error", (err: Error) => reject(new SodaError({ sdMessage: `soda: zip write error: ${err.message}` })));
    // addFile failures (a streamed source file that is missing or unreadable)
    // surface on the ZipFile itself, not the output stream, so reject through
    // the same wrapper rather than letting them escape unhandled.
    zip.on("error", (err: Error) => reject(new SodaError({ sdMessage: `soda: cannot pack a streamed file into ${path}: ${err.message}` })));
    zip.outputStream.pipe(out);

    for (const e of entries) {
      if ("data" in e) {
        // Compress only when the payload is large enough to win against
        // deflate overhead. 64 bytes is the conventional crossover point
        // for short ASCII payloads.
        const compress = e.data.length > 64;
        zip.addBuffer(e.data, e.name, { compress });
      } else {
        // File-backed: yazl streams the file from disk and computes the CRC
        // incrementally, so a large facet never materializes as a full Buffer
        // in this process. A larger-than-trivial file is always worth deflating.
        zip.addFile(e.sourcePath, e.name, { compress: true });
      }
    }
    zip.end();
  });
}
