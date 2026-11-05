import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { shelfPath } from "../../src/workspace/shelves.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";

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

async function sharedShelf(r: TestRepo, eol = "\n") {
  const src = await r.newCl("source");
  const sibling = await r.newCl("sibling");
  r.writeFile("shared.txt", "1\nA\n3\nD\n5\nB\n7\n".replaceAll("\n", eol));
  assert.equal((await r.runSd(["chunk", "-c", src, "shared.txt:2-2"])).status, 0);
  assert.equal((await r.runSd(["chunk", "-c", sibling, "shared.txt:6-6"])).status, 0);
  assert.equal((await r.runSd(["change", "-b", src, "-d", "protected shared shelf"])).status, 0);
  const saved = await r.runSd(["shelf", "save", src]);
  assert.equal(saved.status, 0, saved.stdout || saved.stderr);
  return { id: savedId(saved), sibling, dst: await r.newCl("target") };
}

describe("sd shelf restore is a transactional pop", () => {
  it("previews shared restoration without changing work, ownership or the shelf", async (t) => {
    const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
    t.after(() => r.destroy());
    const { id, dst } = await sharedShelf(r);
    const pending = r.readPending();
    const work = r.readFile("shared.txt");
    const archive = shelfPath(repoWorkspaceDir(r.cwd), id);
    const raw = fs.readFileSync(archive);
    const preview = await r.runSd(["shelf", "restore", id, "-c", dst, "-n"]);
    assert.equal(preview.status, 0, preview.stdout || preview.stderr);
    assert.equal(JSON.parse(preview.stdout).data[0].dryRun, true);
    assert.equal(r.readFile("shared.txt"), work);
    assert.deepEqual(r.readPending(), pending);
    assert.deepEqual(fs.readFileSync(archive), raw);
  });

  it("keeps an interrupted shared restore in custody when preview is requested", async (t) => {
    const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
    t.after(() => r.destroy());
    const { id, dst } = await sharedShelf(r);
    const write = getHostFs().writeFileSync.bind(getHostFs());
    let failed = false;
    t.mock.method(getHostFs(), "writeFileSync", (...args: Parameters<typeof write>) => {
      if (!failed && String(args[0]) === path.join(r.cwd, "shared.txt")) {
        failed = true;
        throw new Error("interrupted restore before preview");
      }
      return write(...args);
    });
    assert.equal((await r.runSd(["shelf", "restore", id, "-c", dst])).status, 1);
    const pending = r.readPending();
    const work = r.readFile("shared.txt");
    const archive = shelfPath(repoWorkspaceDir(r.cwd), id);
    const raw = fs.readFileSync(archive);
    const preview = await r.runSd(["shelf", "restore", id, "-c", dst, "-n"]);
    assert.equal(preview.status, 1, preview.stdout || preview.stderr);
    assert.equal(JSON.parse(preview.stdout).detail?.code, "OWNERSHIP_RECOVERY_REQUIRED");
    assert.equal(r.readFile("shared.txt"), work);
    assert.deepEqual(r.readPending(), pending);
    assert.deepEqual(fs.readFileSync(archive), raw);
  });

  it("restores a cleaned shared shelf in checkout form", async (t) => {
    const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
    t.after(() => r.destroy());
    assert.equal(r.runGit(["config", "core.autocrlf", "true"]).status, 0);
    const { id, sibling, dst } = await sharedShelf(r, "\r\n");
    const restored = await r.runSd(["shelf", "restore", id, "-c", dst]);
    assert.equal(restored.status, 0, restored.stdout || restored.stderr);
    assert.equal(r.readFile("shared.txt"), "1\r\nA\r\n3\r\nD\r\n5\r\nB\r\n7\r\n");
    assert.deepEqual(JSON.parse((await r.runSd(["chunks", "shared.txt"])).stdout).data.map((chunk: { cl: string }) => chunk.cl), [dst, "default", sibling]);
    assert.equal(r.readPending().changelists[dst]?.blocks?.[0]?.op, "submit");
  });

  for (const boundary of ["work", "metadata", "pop"]) {
    it(`retries shared restoration after ${boundary} failure with exact sibling ownership`, async (t) => {
      const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
      t.after(() => r.destroy());
      const { id, sibling, dst } = await sharedShelf(r);
      const archive = shelfPath(repoWorkspaceDir(r.cwd), id);
      const raw = fs.readFileSync(archive);
      let failed = false;
      if (boundary === "work") {
        const write = getHostFs().writeFileSync.bind(getHostFs());
        t.mock.method(getHostFs(), "writeFileSync", (...args: Parameters<typeof write>) => {
          if (!failed && String(args[0]) === path.join(r.cwd, "shared.txt")) {
            failed = true;
            throw new Error("injected shelf work failure");
          }
          return write(...args);
        });
      } else if (boundary === "metadata") {
        const rename = getHostFs().renameSync.bind(getHostFs());
        t.mock.method(getHostFs(), "renameSync", (...args: Parameters<typeof rename>) => {
          if (!failed && String(args[1]).endsWith("pending.json") && r.readFile("shared.txt").includes("\nA\n")) {
            failed = true;
            throw new Error("injected shelf metadata failure");
          }
          return rename(...args);
        });
      } else {
        const remove = getHostFs().rmSync.bind(getHostFs());
        t.mock.method(getHostFs(), "rmSync", (...args: Parameters<typeof remove>) => {
          if (!failed && String(args[0]) === archive) {
            failed = true;
            throw new Error("injected shelf pop failure");
          }
          return remove(...args);
        });
      }
      const first = await r.runSd(["shelf", "restore", id, "-c", dst]);
      assert.equal(first.status, 1, first.stdout || first.stderr);
      assert.equal(failed, true);
      assert.deepEqual(fs.readFileSync(archive), raw);
      const retry = await r.runSd(["shelf", "restore", id, "-c", dst]);
      assert.equal(retry.status, 0, retry.stdout || retry.stderr);
      assert.equal(r.readFile("shared.txt"), "1\nA\n3\nD\n5\nB\n7\n");
      const chunks = await r.runSd(["chunks", "shared.txt"]);
      assert.equal(chunks.status, 0, chunks.stdout || chunks.stderr);
      assert.deepEqual(JSON.parse(chunks.stdout).data.map((chunk: { cl: string }) => chunk.cl), [dst, "default", sibling]);
      assert.equal(r.readPending().changelists[dst]?.blocks?.[0]?.op, "submit");
    });
  }

  it("retains a late editor change and the shelf before pop", async (t) => {
    const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
    t.after(() => r.destroy());
    const { id, sibling, dst } = await sharedShelf(r);
    const archive = shelfPath(repoWorkspaceDir(r.cwd), id);
    const raw = fs.readFileSync(archive);
    const edited = "1\nA\n3\nNEW\n5\nB\n7\n";
    const rename = getHostFs().renameSync.bind(getHostFs());
    let injected = false;
    t.mock.method(getHostFs(), "renameSync", (...args: Parameters<typeof rename>) => {
      rename(...args);
      if (!injected && String(args[1]).endsWith("pending.json") && r.readFile("shared.txt").includes("\nA\n")) {
        injected = true;
        r.writeFile("shared.txt", edited);
      }
    });
    const restored = await r.runSd(["shelf", "restore", id, "-c", dst]);
    assert.equal(restored.status, 1, restored.stdout || restored.stderr);
    assert.equal(JSON.parse(restored.stdout).detail?.code, "OWNERSHIP_CHANGED");
    assert.equal(injected, true);
    assert.equal(r.readFile("shared.txt"), edited);
    assert.deepEqual(fs.readFileSync(archive), raw);
    const chunks = await r.runSd(["chunks", "shared.txt"]);
    assert.equal(chunks.status, 0, chunks.stdout || chunks.stderr);
    assert.deepEqual(JSON.parse(chunks.stdout).data.map((chunk: { cl: string }) => chunk.cl), [dst, "default", sibling]);
  });

  for (const kind of ["replacement", "insertion"]) {
    it(`preserves the shelf, work and metadata for an overlapping ${kind}, including force`, async (t) => {
      const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
      t.after(() => r.destroy());
      const { id, sibling, dst } = await sharedShelf(r);
      const work = kind === "replacement" ? "1\nNEW\n3\nD\n5\nB\n7\n" : "1\n2\nNEW\n3\nD\n5\nB\n7\n";
      r.writeFile("shared.txt", work);
      assert.equal((await r.runSd(["chunk", "-c", sibling, kind === "replacement" ? "shared.txt:2-2" : "shared.txt:3-3"])).status, 0);
      const pending = r.readPending();
      const archive = shelfPath(repoWorkspaceDir(r.cwd), id);
      const raw = fs.readFileSync(archive);
      for (const flags of [[], ["-f"]]) {
        const result = await r.runSd(["shelf", "restore", id, "-c", dst, ...flags]);
        assert.equal(result.status, 1, result.stdout || result.stderr);
        assert.equal(JSON.parse(result.stdout).detail?.code, "OWNERSHIP_UNRESOLVED");
        assert.equal(r.readFile("shared.txt"), work);
        assert.deepEqual(r.readPending(), pending);
        assert.deepEqual(fs.readFileSync(archive), raw);
      }
    });
  }

  it("can consume a previously kept shared restoration without duplicating its regions", async (t) => {
    const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
    t.after(() => r.destroy());
    const { id, sibling, dst } = await sharedShelf(r);
    for (const flags of [["-k"], []]) {
      const result = await r.runSd(["shelf", "restore", id, "-c", dst, ...flags]);
      assert.equal(result.status, 0, result.stdout || result.stderr);
      assert.equal(r.readFile("shared.txt"), "1\nA\n3\nD\n5\nB\n7\n");
      const chunks = await r.runSd(["chunks", "shared.txt"]);
      assert.equal(chunks.status, 0, chunks.stdout || chunks.stderr);
      assert.deepEqual(JSON.parse(chunks.stdout).data.map((chunk: { cl: string }) => chunk.cl), [dst, "default", sibling]);
    }
  });

  it("transports a shared shelf to a moved HEAD and retains sibling and default edits", async (t) => {
    const r = new TestRepo({ seed: [["shared.txt", "1\n2\n3\n4\n5\n6\n7\n", "base"]] });
    t.after(() => r.destroy());
    const { id, sibling, dst } = await sharedShelf(r);
    r.writeFile("shared.txt", "1\n2\n3\n4\n5\n6\nHEAD\n");
    assert.equal(r.runGit(["add", "shared.txt"]).status, 0);
    assert.equal(r.runGit(["commit", "-qm", "advance base"]).status, 0);
    r.writeFile("shared.txt", "1\n2\n3\nD\n5\nB\nHEAD\n");
    const result = await r.runSd(["shelf", "restore", id, "-c", dst, "-f"]);
    assert.equal(result.status, 0, result.stdout || result.stderr);
    assert.equal(r.readFile("shared.txt"), "1\nA\n3\nD\n5\nB\nHEAD\n");
    const chunks = await r.runSd(["chunks", "shared.txt"]);
    assert.equal(chunks.status, 0, chunks.stdout || chunks.stderr);
    assert.deepEqual(JSON.parse(chunks.stdout).data.map((chunk: { cl: string }) => chunk.cl), [dst, "default", sibling]);
  });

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
