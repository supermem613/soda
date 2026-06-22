// Streaming pack writer: writeArchive accepts file-backed entries that stream
// from disk instead of holding the whole facet as an in-memory Buffer. This is
// what keeps `sd pack` bounded in memory when an agent packs a CL larger than
// comfortable RAM.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { readArchive, writeArchive } from "../../src/pack/zip.js";

function tmpDir(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-zip-")));
}

describe("writeArchive streaming entries", () => {
  it("round-trips a file-backed entry streamed from disk", async () => {
    const dir = tmpDir();
    try {
      const src = path.join(dir, "facet.bin");
      const bytes = Buffer.from("a".repeat(5000) + "\u0000binary\u00ff", "binary");
      fs.writeFileSync(src, bytes);
      const out = path.join(dir, "out.dpk");

      await writeArchive(out, [{ name: "big-facet", sourcePath: src }]);
      const entries = await readArchive(out);
      assert.ok(entries.has("big-facet"), "file-backed entry must be present in the archive");
      assert.ok(entries.get("big-facet")!.equals(bytes), "streamed bytes must round-trip exactly");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("still round-trips a buffer-backed entry", async () => {
    const dir = tmpDir();
    try {
      const out = path.join(dir, "out.dpk");
      const data = Buffer.from([0x00, 0x01, 0xff, 0xfe]);
      await writeArchive(out, [{ name: "small", data }]);
      const entries = await readArchive(out);
      assert.ok(entries.get("small")!.equals(data));
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("mixes file- and buffer-backed entries in order", async () => {
    const dir = tmpDir();
    try {
      const src = path.join(dir, "f.txt");
      fs.writeFileSync(src, Buffer.from("from-disk\n"));
      const out = path.join(dir, "out.dpk");
      await writeArchive(out, [
        { name: "_MANIFEST", data: Buffer.from("manifest\n") },
        { name: "facet", sourcePath: src },
      ]);
      const entries = await readArchive(out);
      assert.deepEqual(Array.from(entries.keys()), ["_MANIFEST", "facet"], "entry order must be preserved");
      assert.equal(entries.get("_MANIFEST")!.toString(), "manifest\n");
      assert.equal(entries.get("facet")!.toString(), "from-disk\n");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("rejects with a SodaError when a file-backed source is missing", async () => {
    const dir = tmpDir();
    try {
      const out = path.join(dir, "out.dpk");
      await assert.rejects(
        () => writeArchive(out, [{ name: "ghost", sourcePath: path.join(dir, "does-not-exist.bin") }]),
        /cannot pack a streamed file|ENOENT|no such file/i,
      );
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
