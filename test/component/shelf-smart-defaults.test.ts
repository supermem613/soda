import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("sd shelf / pack smart defaults", () => {
  it("shelf save without cl uses the non-empty default changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const opened = await r.open("edit", ["a.txt"], { content: "default-wip\n" });
      assert.equal(opened.status, 0, opened.stderr);

      const saved = await r.runSd(["shelf", "save"]);
      assert.equal(saved.status, 0, saved.stderr);
      const body = /* SAFETY: asserted as { data: Array<{ id: string; sourceCl: string; inferred: boolean }>; }. */ JSON.parse(saved.stdout) as {
        data: Array<{ id: string; sourceCl: string; inferred: boolean }>;
      };
      assert.equal(body.data[0]?.sourceCl, "default");
      assert.equal(body.data[0]?.inferred, true);
      assert.match(body.data[0]?.id ?? "", /^s-[0-9a-hjkmnp-tv-z]{10}$/);
    } finally {
      r.destroy();
    }
  });

  it("shelf restore/show without id use the sole shelf", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const opened = await r.open("edit", ["a.txt"], { content: "shelved\n" });
      assert.equal(opened.status, 0, opened.stderr);
      const saved = await r.runSd(["shelf", "save", "default"]);
      assert.equal(saved.status, 0, saved.stderr);
      const id = (/* SAFETY: asserted as { data: Array<{ id: string }> }. */ JSON.parse(saved.stdout) as { data: Array<{ id: string }> }).data[0].id;

      const shown = await r.runSd(["shelf", "show"]);
      assert.equal(shown.status, 0, shown.stderr);
      const showBody = /* SAFETY: asserted as { data: Array<{ id: string; inferred: boolean; path: string }>; }. */ JSON.parse(shown.stdout) as {
        data: Array<{ id: string; inferred: boolean; path: string }>;
      };
      assert.equal(showBody.data[0]?.id, id);
      assert.equal(showBody.data[0]?.inferred, true);
      assert.equal(showBody.data[0]?.path, "a.txt");

      const restored = await r.runSd(["shelf", "restore"]);
      assert.equal(restored.status, 0, restored.stderr);
      const restoreBody = /* SAFETY: asserted as { data: Array<{ id: string; inferred: boolean; path: string; cl: string }>; }. */ JSON.parse(restored.stdout) as {
        data: Array<{ id: string; inferred: boolean; path: string; cl: string }>;
      };
      assert.equal(restoreBody.data[0]?.id, id);
      assert.equal(restoreBody.data[0]?.inferred, true);
      assert.equal(restoreBody.data[0]?.cl, "default");
      assert.equal(r.readFile("a.txt"), "shelved\n");
    } finally {
      r.destroy();
    }
  });

  it("pack without change packs the non-empty default changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const opened = await r.open("edit", ["a.txt"], { content: "packed\n" });
      assert.equal(opened.status, 0, opened.stderr);

      const packed = await r.runSd(["pack", "-o", "out.dpk"]);
      assert.equal(packed.status, 0, packed.stderr);
      const body = /* SAFETY: asserted as { data: Array<{ cl: string; inferred: boolean; fileCount: number }>; }. */ JSON.parse(packed.stdout) as {
        data: Array<{ cl: string; inferred: boolean; fileCount: number }>;
      };
      assert.equal(body.data[0]?.cl, "default");
      assert.equal(body.data[0]?.inferred, true);
      assert.equal(body.data[0]?.fileCount, 1);
    } finally {
      r.destroy();
    }
  });

  it("shelf restore without id refuses when multiple shelves exist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"], ["b.txt", "base\n", "base"]] });
    try {
      const openA = await r.open("edit", ["a.txt"], { content: "a\n" });
      assert.equal(openA.status, 0, openA.stderr);
      const saveA = await r.runSd(["shelf", "save", "default"]);
      assert.equal(saveA.status, 0, saveA.stderr);

      const openB = await r.open("edit", ["b.txt"], { content: "b\n" });
      assert.equal(openB.status, 0, openB.stderr);
      const saveB = await r.runSd(["shelf", "save", "default"]);
      assert.equal(saveB.status, 0, saveB.stderr);

      const restored = await r.runSd(["shelf", "restore"]);
      assert.notEqual(restored.status, 0, restored.stdout);
      const err = /* SAFETY: asserted as { error: string; hint?: string }. */ JSON.parse(restored.stdout) as { error: string; hint?: string };
      assert.match(err.error, /ambiguous shelf/i);
      assert.ok(err.hint);
      assert.match(err.hint!, /shelf restore s-/);
    } finally {
      r.destroy();
    }
  });
});
