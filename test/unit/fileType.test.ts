import { describe, it } from "node:test";
import assert from "node:assert/strict";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { detectFileType, guessTypeByExtension, resolveFileType } from "../../src/domain/fileType.js";

const SNIFF_BYTES = 8192;

function withTempDir(fn: (dir: string) => void): void {
  const dir = nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-filetype-"));
  try {
    fn(dir);
  } finally {
    nodeFs.rmSync(dir, { recursive: true, force: true });
  }
}

function write(dir: string, name: string, buf: Buffer): string {
  const p = path.join(dir, name);
  nodeFs.writeFileSync(p, buf);
  return p;
}

describe("file type classification", () => {
  it("classifies by the leading sniff window, independent of total file size", () => {
    withTempDir((dir) => {
      // Far larger than the sniff window, so a size-independent classifier and a
      // whole-file one must still agree.
      const big = Buffer.alloc(4 * 1024 * 1024, 0x61);

      const text = write(dir, "big-text.dat", big);
      assert.equal(detectFileType(text), "text");

      const leadingNul = Buffer.from(big);
      leadingNul[0] = 0;
      assert.equal(detectFileType(write(dir, "big-binary.dat", leadingNul)), "binary");

      const nulAtWindowEdge = Buffer.from(big);
      nulAtWindowEdge[SNIFF_BYTES - 1] = 0;
      assert.equal(detectFileType(write(dir, "edge-binary.dat", nulAtWindowEdge)), "binary");
    });
  });

  it("ignores bytes past the sniff window, so classification cost need not scale with size", () => {
    withTempDir((dir) => {
      const buf = Buffer.alloc(4 * 1024 * 1024, 0x61);
      // The documented heuristic only inspects the first 8KB. A NUL after that
      // window is deliberately not seen, which is what lets the reader stop
      // short instead of consuming the whole file.
      buf[SNIFF_BYTES] = 0;
      buf[buf.length - 1] = 0;
      assert.equal(detectFileType(write(dir, "late-nul.dat", buf)), "text");
    });
  });

  it("classifies a file shorter than the sniff window", () => {
    withTempDir((dir) => {
      assert.equal(detectFileType(write(dir, "tiny.txt", Buffer.from("hello\n"))), "text");
      assert.equal(detectFileType(write(dir, "tiny.bin", Buffer.from([0x61, 0x00, 0x62]))), "binary");
      assert.equal(detectFileType(write(dir, "empty.txt", Buffer.alloc(0))), "text");
    });
  });

  it("falls back to the extension when the bytes cannot be read", () => {
    withTempDir((dir) => {
      assert.equal(detectFileType(path.join(dir, "missing.png")), "binary");
      assert.equal(detectFileType(path.join(dir, "missing.txt")), "text");
      // A directory is not readable as a file and must take the same fallback.
      nodeFs.mkdirSync(path.join(dir, "sub.png"));
      assert.equal(detectFileType(path.join(dir, "sub.png")), "binary");
    });
  });

  it("types by extension without reading bytes", () => {
    withTempDir((dir) => {
      // Contents say binary, extension says text: the guess must ignore bytes.
      const p = write(dir, "mislabeled.txt", Buffer.from([0x00, 0x00]));
      assert.equal(guessTypeByExtension(p), "text");
      assert.equal(detectFileType(p), "binary");
    });
  });

  it("resolves on-disk type for regular files", () => {
    withTempDir((dir) => {
      assert.equal(resolveFileType(write(dir, "a.txt", Buffer.from("plain\n"))), "text");
      assert.equal(resolveFileType(write(dir, "b.dat", Buffer.from([0x00]))), "binary");
    });
  });
});
