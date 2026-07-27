// `sd diff` batches many files through few `git diff --no-index` invocations
// and splits the combined output back apart. Attribution is the risk: a section
// matched to the wrong file, or dropped, would silently corrupt the diff for a
// path the user is looking at. These cases push nested paths, shared base
// names, and a file count well past one, then check every record individually.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  diff?: string;
}

async function fileRecords(r: RealSdRepo): Promise<Map<string, DiffRecord>> {
  const out = await r.runSd(["diff"]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  const data = (JSON.parse(out.stdout) as { data: DiffRecord[] }).data;
  const byPath = new Map<string, DiffRecord>();
  for (const record of data) {
    if (record.kind === "file" && record.path) {
      byPath.set(record.path, record);
    }
  }
  return byPath;
}

describe("sd diff attributes every batched file to the right record", () => {
  it("keeps nested paths and shared base names apart", async () => {
    const r = new RealSdRepo();
    try {
      // Three different paths that all end in the same base name, plus depth,
      // so an attribution keyed on anything but the target itself would cross
      // them over.
      const paths = ["a/util.ts", "b/deep/util.ts", "c/deeper/still/util.ts", "root.ts"];
      for (const [i, p] of paths.entries()) {
        r.writeFile(p, `original ${i}\nshared\n`);
      }
      r.git(["add", "."]);
      r.git(["commit", "-qm", "seed"]);
      assert.equal((await r.runSd(["init"])).status, 0);

      for (const [i, p] of paths.entries()) {
        r.writeFile(p, `edited ${i}\nshared\n`);
      }
      assert.equal((await r.runSd(["assign", "-c", "default", ...paths])).status, 0);

      const records = await fileRecords(r);
      for (const [i, p] of paths.entries()) {
        const record = records.get(p);
        assert.ok(record, `a record exists for ${p}`);
        assert.match(record!.diff ?? "", new RegExp(`^\\+edited ${i}$`, "m"), `${p} carries its own added line`);
        assert.match(record!.diff ?? "", new RegExp(`^-original ${i}$`, "m"), `${p} carries its own removed line`);
      }
    } finally {
      r.destroy();
    }
  });

  it("gives each file of a wide changelist its own patch", async () => {
    const r = new RealSdRepo();
    try {
      const count = 12;
      const paths = Array.from({ length: count }, (_, i) => `pkg${i % 4}/mod${i}.txt`);
      for (const [i, p] of paths.entries()) {
        r.writeFile(p, `line one ${i}\nline two\nline three\n`);
      }
      r.git(["add", "."]);
      r.git(["commit", "-qm", "seed"]);
      assert.equal((await r.runSd(["init"])).status, 0);

      for (const [i, p] of paths.entries()) {
        r.writeFile(p, `line one ${i}\nline two CHANGED ${i}\nline three\n`);
      }
      assert.equal((await r.runSd(["assign", "-c", "default", ...paths])).status, 0);

      const records = await fileRecords(r);
      assert.equal(records.size, count, "every opened file has a diff record");
      for (const [i, p] of paths.entries()) {
        const diff = records.get(p)?.diff ?? "";
        assert.match(diff, new RegExp(`^\\+line two CHANGED ${i}$`, "m"), `${p} carries its own change`);
        // A section attributed to the wrong file would show a sibling's marker.
        const strayMarkers = [...diff.matchAll(/^\+line two CHANGED (\d+)$/gm)].map((m) => Number(m[1]));
        assert.deepEqual(strayMarkers, [i], `${p} carries only its own change marker`);
      }
    } finally {
      r.destroy();
    }
  });

  it("diffs a file whose content is large enough to matter", async () => {
    const r = new RealSdRepo();
    try {
      // Big enough to exercise the batched materialization on real content,
      // small enough to stay fast. sd diff has a pre-existing memory ceiling
      // above roughly twenty thousand lines, which this deliberately stays
      // well under.
      const lines = 1200;
      const body = Array.from({ length: lines }, (_, i) => `line ${i}`).join("\n");
      r.writeFile("big/data.txt", `${body}\n`);
      r.writeFile("small.txt", "small\n");
      r.git(["add", "."]);
      r.git(["commit", "-qm", "seed"]);
      assert.equal((await r.runSd(["init"])).status, 0);

      r.writeFile("big/data.txt", `${body.replace(`line ${lines / 2}`, "line CHANGED HERE")}\n`);
      r.writeFile("small.txt", "small edited\n");
      assert.equal((await r.runSd(["assign", "-c", "default", "big/data.txt", "small.txt"])).status, 0);

      const records = await fileRecords(r);
      assert.match(records.get("big/data.txt")?.diff ?? "", /^\+line CHANGED HERE$/m, "the large file diffs");
      assert.match(records.get("small.txt")?.diff ?? "", /^\+small edited$/m, "its neighbour still diffs");
    } finally {
      r.destroy();
    }
  });
});
