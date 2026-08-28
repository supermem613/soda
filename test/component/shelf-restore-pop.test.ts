import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

function savedId(res: { stdout: string }): string {
  const id = /* SAFETY: asserted as string. */ json(res).data[0].id as string;
  assert.match(id, /^s-[0-9a-hjkmnp-tv-z]{10}$/, `expected minted shelf id, got ${res.stdout}`);
  return id;
}

function shelfPresent(res: { stdout: string }, id: string): boolean {
  return json(res).data.some((e) => e.id === id);
}

describe("sd shelf restore is a transactional pop", () => {
  it("pops (consumes) the shelf by default after restoring its content", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const id = savedId(await r.runSd(["shelf", "save", src]));

      const dst = await r.newCl("dst");
      const u = await r.runSd(["shelf", "restore", id, "-c", dst]);
      assert.equal(u.status, 0, u.stderr || u.stdout);
      assert.equal(r.readFile("a.txt"), "shelved\n", "restore must write the shelved content");

      assert.equal(
        shelfPresent(await r.runSd(["shelf", "list"]), id),
        false,
        "restore must pop (consume) the shelf by default so nothing is left behind",
      );
    } finally {
      r.destroy();
    }
  });

  it("retains the shelf when restored with -k", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const id = savedId(await r.runSd(["shelf", "save", src]));

      const dst = await r.newCl("dst");
      const u = await r.runSd(["shelf", "restore", id, "-k", "-c", dst]);
      assert.equal(u.status, 0, u.stderr || u.stdout);
      assert.equal(r.readFile("a.txt"), "shelved\n", "restore -k must still write the shelved content");

      assert.equal(
        shelfPresent(await r.runSd(["shelf", "list"]), id),
        true,
        "restore -k must retain the shelf (apply, not pop)",
      );
    } finally {
      r.destroy();
    }
  });

  it("refuses before any write when the target path carries real WIP, leaving workspace and shelf intact", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      const id = savedId(await r.runSd(["shelf", "save", src]));

      // After the one-way save the worktree is back at base. Introduce real
      // local WIP at the same path so restore's three-way guard must refuse.
      await r.open("edit", ["a.txt"], { content: "local-wip\n" });
      assert.equal(r.readFile("a.txt"), "local-wip\n");

      const u = await r.runSd(["shelf", "restore", id]);
      assert.notEqual(u.status, 0, "restore must refuse when the target path has conflicting local WIP");
      assert.equal(r.readFile("a.txt"), "local-wip\n", "a refused restore must not overwrite the workspace");
      assert.equal(
        shelfPresent(await r.runSd(["shelf", "list"]), id),
        true,
        "a refused restore must not pop the shelf",
      );
    } finally {
      r.destroy();
    }
  });

  it("addresses the shelf by its minted id, not the source CL name", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      savedId(await r.runSd(["shelf", "save", src]));

      const byName = await r.runSd(["shelf", "restore", src]);
      assert.notEqual(byName.status, 0, "restore must not resolve a shelf by its source CL name");
    } finally {
      r.destroy();
    }
  });
});
