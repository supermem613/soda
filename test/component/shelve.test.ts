import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

function json(res: { stdout: string }): { ok: boolean; command: string; data: Array<JsonObject> } {
  return /* SAFETY: asserted as { ok: boolean; command: string; data: Array<JsonObject> }. */ JSON.parse(res.stdout) as { ok: boolean; command: string; data: Array<JsonObject> };
}

function shelfId(res: { stdout: string }): string {
  return /* SAFETY: asserted as string. */ json(res).data[0].id as string;
}

describe("sd shelf surface", () => {
  it("shelf save creates an inspectable shelf and drains the source CL from opened", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const src = await r.newCl("src");
      const opened = await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal(opened.status, 0, opened.stderr);

      const created = await r.runSd(["shelf", "save", src]);
      assert.equal(created.status, 0, created.stderr);
      const id = shelfId(created);

      const shown = await r.runSd(["shelf", "show", id]);
      assert.equal(shown.status, 0, shown.stderr);
      const showRows = json(shown).data;
      assert.ok(showRows.some((row) => row.id === id && row.sourceCl === src && row.path === "a.txt"), `expected a.txt in show output: ${shown.stdout}`);

      const openedAfter = await r.runSd(["opened"]);
      assert.equal(openedAfter.status, 0, openedAfter.stderr);
      const openedPayload = /* SAFETY: asserted as { data?: { changelists?: Array<{ cl: string; files?: Array<JsonObject> }> } }. */ JSON.parse(openedAfter.stdout) as { data?: { changelists?: Array<{ cl: string; files?: Array<JsonObject> }> } };
      const present = (openedPayload.data?.changelists ?? []).some((entry) => entry.cl === src);
      assert.equal(present, false, `expected ${src} to be drained from opened: ${openedAfter.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("lists, shows, and deletes shelves", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const created = await r.runSd(["shelf", "save", src]);
      assert.equal(created.status, 0, created.stderr);
      const id = shelfId(created);

      const listed = await r.runSd(["shelf", "list"]);
      assert.equal(listed.status, 0, listed.stderr);
      const listedRows = json(listed).data;
      assert.ok(listedRows.some((row) => row.id === id && row.sourceCl === src), `expected ${id} in list output: ${listed.stdout}`);

      const shown = await r.runSd(["shelf", "show", id]);
      assert.equal(shown.status, 0, shown.stderr);
      const showRows = json(shown).data;
      assert.ok(showRows.some((row) => row.id === id && row.sourceCl === src && row.path === "a.txt"), `expected a.txt in show output: ${shown.stdout}`);

      const deleted = await r.runSd(["shelf", "delete", id]);
      assert.equal(deleted.status, 0, deleted.stderr);

      const listedAgain = await r.runSd(["shelf", "list"]);
      assert.equal(listedAgain.status, 0, listedAgain.stderr);
      const remaining = json(listedAgain).data;
      assert.equal(remaining.some((row) => row.id === id), false, `expected ${id} to be deleted: ${listedAgain.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects legacy shelve and top-level unshelve surfaces", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const src = await r.newCl("src");
      const legacyShelveFlag = await r.runSd(["shelve", "-c", src]);
      assert.notEqual(legacyShelveFlag.status, 0, "old shelve -c form should be rejected");
      const legacyShelveRoot = await r.runSd(["shelve", "save", src]);
      assert.notEqual(legacyShelveRoot.status, 0, "old shelve root should be rejected");

      const unknown = await r.runSd(["unshelve"]);
      assert.notEqual(unknown.status, 0, "top-level unshelve should be rejected");

      const schema = await r.runSd(["schema"]);
      assert.equal(schema.status, 0, schema.stderr);
      const schemaDoc = /* SAFETY: asserted as { commands?: Array<{ path?: string[] }> }. */ JSON.parse(schema.stdout) as { commands?: Array<{ path?: string[] }> };
      const commands = schemaDoc.commands ?? [];
      const paths = new Set(commands.map((entry) => entry.path?.join(" ") ?? ""));
      assert.equal(paths.has("unshelve"), false, `expected unshelve to be removed from schema: ${schema.stdout}`);
      assert.equal(paths.has("shelve"), false, `expected shelve to be removed from schema: ${schema.stdout}`);
      assert.equal(paths.has("shelf list"), true, `expected shelf list to be present in schema: ${schema.stdout}`);
      assert.equal(paths.has("shelf show"), true, `expected shelf show to be present in schema: ${schema.stdout}`);
      assert.equal(paths.has("shelf restore"), true, `expected shelf restore to be present in schema: ${schema.stdout}`);
      assert.equal(paths.has("shelf delete"), true, `expected shelf delete to be present in schema: ${schema.stdout}`);
    } finally {
      r.destroy();
    }
  });
});
