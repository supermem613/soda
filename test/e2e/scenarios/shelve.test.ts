import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function json(res: { stdout: string }): { ok: boolean; command: string; data: Array<Record<string, unknown>> } {
  return JSON.parse(res.stdout) as { ok: boolean; command: string; data: Array<Record<string, unknown>> };
}

describe("sd shelve surface", () => {
  it("lists, shows, and deletes shelves", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const created = await r.runSd(["shelve", "save", src]);
      assert.equal(created.status, 0, created.stderr);

      const listed = await r.runSd(["shelve", "list"]);
      assert.equal(listed.status, 0, listed.stderr);
      const listedRows = json(listed).data;
      assert.ok(listedRows.some((row) => row.cl === src), `expected ${src} in list output: ${listed.stdout}`);

      const shown = await r.runSd(["shelve", "show", src]);
      assert.equal(shown.status, 0, shown.stderr);
      const showRows = json(shown).data;
      assert.ok(showRows.some((row) => row.cl === src && row.path === "a.txt"), `expected a.txt in show output: ${shown.stdout}`);

      const deleted = await r.runSd(["shelve", "delete", src]);
      assert.equal(deleted.status, 0, deleted.stderr);

      const listedAgain = await r.runSd(["shelve", "list"]);
      assert.equal(listedAgain.status, 0, listedAgain.stderr);
      const remaining = json(listedAgain).data;
      assert.equal(remaining.some((row) => row.cl === src), false, `expected ${src} to be deleted: ${listedAgain.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects legacy shelve and unshelve surfaces", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const src = await r.newCl("src");
      const legacyShelveFlag = await r.runSd(["shelve", "-c", src]);
      assert.notEqual(legacyShelveFlag.status, 0, "old shelve -c form should be rejected");

      const unknown = await r.runSd(["unshelve"]);
      assert.notEqual(unknown.status, 0, "top-level unshelve should be rejected");

      const schema = await r.runSd(["schema"]);
      assert.equal(schema.status, 0, schema.stderr);
      const schemaDoc = JSON.parse(schema.stdout) as { commands?: Array<{ path?: string[] }> };
      const commands = schemaDoc.commands ?? [];
      const paths = new Set(commands.map((entry) => entry.path?.join(" ") ?? ""));
      assert.equal(paths.has("unshelve"), false, `expected unshelve to be removed from schema: ${schema.stdout}`);
      assert.equal(paths.has("shelve list"), true, `expected shelve list to be present in schema: ${schema.stdout}`);
      assert.equal(paths.has("shelve show"), true, `expected shelve show to be present in schema: ${schema.stdout}`);
      assert.equal(paths.has("shelve delete"), true, `expected shelve delete to be present in schema: ${schema.stdout}`);
    } finally {
      r.destroy();
    }
  });
});
