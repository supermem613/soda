import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string } {
  return JSON.parse(res.stdout);
}

async function idForSource(r: TestRepo, sourceCl: string): Promise<string> {
  const listed = json(await r.runSd(["shelf", "list"]));
  const row = listed.data.find((entry) => entry.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}: ${JSON.stringify(listed.data)}`);
  return /* SAFETY: asserted as string. */ row.id as string;
}

function shelfIds(res: { stdout: string }): string[] {
  return json(res).data.map((row) => /* SAFETY: asserted as string. */ row.id as string);
}

describe("sd shelf decoupling from source changelist", () => {
  it("deletes a changelist that shares a name with a shelf's source (guard dissolved)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("work");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const saved = await r.runSd(["shelf", "save", src]);
      assert.equal(saved.status, 0, saved.stderr);
      const id = await idForSource(r, src);

      // save is a one-way transform: the source CL is drained and pruned.
      // Recreate a changelist reusing that name so it coexists with the shelf
      // whose sourceCl metadata still records it.
      const recreate = await r.runSd(["change", src]);
      assert.equal(recreate.status, 0, recreate.stderr);

      // Deleting that changelist must succeed even though a shelf records it as
      // its source. Shelf identity is the id, so the two lifetimes are
      // independent and no filename delete-guard couples them.
      const del = await r.runSd(["change", "delete", src]);
      assert.equal(del.status, 0, `expected change delete to succeed with a coexisting shelf: ${del.stdout}`);

      // The shelf survives the changelist deletion, still addressable by id.
      assert.deepEqual(shelfIds(await r.runSd(["shelf", "list"])), [id]);
    } finally {
      r.destroy();
    }
  });

  it("resolves show by shelf id and rejects the source changelist name", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("work");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const id = await idForSource(r, src);

      const showId = await r.runSd(["shelf", "show", id]);
      assert.equal(showId.status, 0, showId.stderr);
      assert.deepEqual(json(showId).data.map((row) => row.path), ["a.txt"]);

      // The source changelist name is metadata, not an address.
      const showCl = await r.runSd(["shelf", "show", src]);
      assert.equal(showCl.status, 1, `expected CL-name address to be rejected: ${showCl.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("delete by id discards the shelf without restoring its files", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("work");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const id = await idForSource(r, src);

      const del = await r.runSd(["shelf", "delete", id]);
      assert.equal(del.status, 0, del.stderr);

      // discard-without-restore: the working tree keeps its post-save have-rev
      // content, and the shelf is gone.
      assert.equal(r.readFile("a.txt"), "base\n");
      assert.deepEqual(shelfIds(await r.runSd(["shelf", "list"])), []);
    } finally {
      r.destroy();
    }
  });
});
