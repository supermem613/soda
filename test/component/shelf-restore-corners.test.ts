import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { readArchive, writeArchive } from "../../src/pack/zip.js";
import { decodeManifest, facetNames, facetStem } from "../../src/pack/manifest.js";
import { shelfPath } from "../../src/workspace/shelves.js";
import { TestRepo } from "./harness.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

async function idForSource(r: TestRepo, sourceCl: string): Promise<string> {
  const listed = json(await r.runSd(["shelf", "list"]));
  const row = listed.data.find((e) => e.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}: ${JSON.stringify(listed.data)}`);
  return /* SAFETY: asserted as string. */ row.id as string;
}

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const data = /* SAFETY: asserted as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> }. */ json(res).data as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> };
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

function openedChangelist(res: { stdout: string }, cl: string): { blockedOperations?: string[]; files?: JsonRecord[] } | undefined {
  const data = /* SAFETY: asserted as { changelists?: Array<{ cl: string; blockedOperations?: string[]; files?: JsonRecord[] }> }. */ json(res).data as { changelists?: Array<{ cl: string; blockedOperations?: string[]; files?: JsonRecord[] }> };
  return (data.changelists ?? []).find((record) => record.cl === cl);
}

function blockedSubmit(res: { stdout: string }): string[] {
  const data = /* SAFETY: asserted as { summary?: { blockedSubmit?: string[] } }. */ json(res).data as { summary?: { blockedSubmit?: string[] } };
  return data.summary?.blockedSubmit ?? [];
}

describe("sd shelf restore", () => {
  it("rejects an edit shelf whose changed payload is missing", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);

      const id = await idForSource(r, src);
      const archivePath = shelfPath(path.join(r.cwd, ".sd"), id);
      const entries = await readArchive(archivePath);
      const manifest = entries.get("_MANIFEST");
      assert.ok(manifest, "shelf archive must contain a manifest");
      const record = decodeManifest(manifest.toString("utf8")).records[0];
      assert.ok(record, "shelf archive must contain an edit record");
      const changedName = facetNames(facetStem(record.seqno, record.depotSpec, record.baseRev)).changed;
      await writeArchive(
        archivePath,
        Array.from(entries.entries())
          .filter(([name]) => name !== changedName)
          .map(([name, data]) => ({ name, data })),
      );
      const pendingBefore = r.readPending();

      const restored = await r.runSd(["shelf", "restore", id]);
      assert.notEqual(restored.status, 0, "restore must reject an edit with no changed payload");
      assert.equal(json(restored).error, `soda: shelf ${id} is missing changed payload for a.txt.`);
      assert.equal(
        json(restored).hint,
        `Replace shelf ${id} with a complete archive, then retry. 'sd shelf show ${id}' lists its records.`,
      );
      assert.equal(r.readFile("a.txt"), "base\n", "failed restore must preserve the committed file");
      assert.deepEqual(r.readPending(), pendingBefore, "failed restore must preserve pending state exactly");
      assert.equal(await idForSource(r, src), id, "failed restore must leave the shelf enumerable");
      const shown = json(await r.runSd(["shelf", "show", id]));
      assert.equal(shown.data.find((row) => row.path === "a.txt")?.action, "edit");
      const deleted = json(await r.runSd(["shelf", "delete", id]));
      assert.equal(deleted.data[0]?.deleted, true, "the corrupt shelf must remain deletable");
    } finally {
      r.destroy();
    }
  });

  it("restores a shelved edit into a target changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);

      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);

      const dst = await r.newCl("dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, u.stderr);

      assert.equal(r.readFile("a.txt"), "shelved\n");
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "a.txt" && f.action === "edit"), `expected shelf restore entry for a.txt, got ${JSON.stringify(files)}`);
      assert.deepEqual(json(u).data.map((row) => row.path), ["a.txt"]);
    } finally {
      r.destroy();
    }
  });

  it("restores submit protection metadata into the target changelist", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("protected-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["change", "-b", src, "-d", "protect"])).status, 0);
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);

      await r.runSd(["revert", "-c", src, "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);

      const dst = await r.newCl("protected-dst");
      const restored = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(restored.status, 0, restored.stderr);

      assert.ok(openedChangelist(await r.runSd(["opened", "-c", dst]), dst)?.blockedOperations?.includes("submit"));
      assert.ok(blockedSubmit(await r.runSd(["status"])).includes(dst));
      const submit = await r.runSd(["submit", "-c", dst, "-d", "blocked after shelf restore"]);
      assert.notEqual(submit.status, 0, "submit must fail after shelf restore restores submit protection");
    } finally {
      r.destroy();
    }
  });

  it("restores submit protection when a whole protected changelist shelf restores multiple files", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "first"],
        ["b.txt", "b\n", "first"],
      ],
    });
    try {
      const src = await r.newCl("protected-all-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "a2\n" });
      await r.open("edit", ["b.txt"], { cl: src, content: "b2\n" });
      assert.equal((await r.runSd(["change", "-b", src, "-d", "protect all"])).status, 0);
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);

      await r.runSd(["revert", "-c", src, "a.txt"]);
      await r.runSd(["revert", "-c", src, "b.txt"]);
      r.runGit(["checkout", "--", "a.txt", "b.txt"]);

      const dst = await r.newCl("protected-all-dst");
      const restored = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(restored.status, 0, restored.stderr);

      const restoredCl = openedChangelist(await r.runSd(["opened", "-c", dst]), dst);
      assert.ok(restoredCl?.blockedOperations?.includes("submit"));
      assert.equal(restoredCl?.files?.length, 2);
      assert.ok(blockedSubmit(await r.runSd(["status"])).includes(dst));
      const submit = await r.runSd(["submit", "-c", dst, "-d", "blocked whole shelf"]);
      assert.notEqual(submit.status, 0, "submit must fail for restored whole protected changelist shelf");
    } finally {
      r.destroy();
    }
  });

  it("refuses to overwrite a dirty workspace file and leaves the file in place", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);

      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);

      r.writeFile("a.txt", "local-edit\n");
      const dst = await r.newCl("dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.notEqual(u.status, 0, "shelf restore should refuse dirty workspace");
      assert.match(json(u).error ?? "", /differs from shelf|local edits|refusing/i);
      assert.equal(r.readFile("a.txt"), "local-edit\n");
    } finally {
      r.destroy();
    }
  });
});
