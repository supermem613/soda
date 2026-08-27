import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { Writable } from "node:stream";
import { TestRepo } from "./harness.js";
import { getHostFs, setHostFs, type HostFs } from "../../src/platform/hostFs.js";
import { shelfPath } from "../../src/workspace/shelves.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string } {
  return JSON.parse(res.stdout);
}

function shelfIds(res: { stdout: string }): string[] {
  return json(res).data.map((row) => /* SAFETY: asserted as string. */ row.id as string);
}

async function idForSource(r: TestRepo, sourceCl: string): Promise<string> {
  const row = json(await r.runSd(["shelf", "list"])).data.find((entry) => entry.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}`);
  return /* SAFETY: asserted as string. */ row.id as string;
}

function openCls(res: { stdout: string }): string[] {
  const parsed = /* SAFETY: asserted as { data?: { changelists?: Array<{ cl: string }> } }. */ JSON.parse(res.stdout) as { data?: { changelists?: Array<{ cl: string }> } };
  return (parsed.data?.changelists ?? []).map((c) => c.cl);
}

/**
 * Run `fn` with `overrides` layered over the live host filesystem so a single
 * syscall can be made to fail on demand. The wrapper delegates every other
 * method to the real backend and is always torn down, so one test's injected
 * fault never leaks into the next.
 */
async function withFaultyFs<T>(overrides: Partial<HostFs>, fn: () => Promise<T>): Promise<T> {
  const real = getHostFs();
  const wrapper = /* SAFETY: asserted as HostFs. */ new Proxy(real, {
    get(target, prop, _recv) {
      if (prop in overrides) {
        return (/* SAFETY: asserted as JsonObject. */ overrides as JsonObject)[prop];
      }
      const v = target[/* SAFETY: asserted as keyof HostFs. */ prop as keyof HostFs];
      return isRuntimeFunction(v) ? v.bind(target) : v;
    },
  }) as HostFs;
  setHostFs(wrapper);
  try {
    return await fn();
  } finally {
    setHostFs(real);
  }
}

function errno(code: string, message: string): NodeJS.ErrnoException {
  const e = /* SAFETY: asserted as NodeJS.ErrnoException. */ new Error(message) as NodeJS.ErrnoException;
  e.code = code;
  return e;
}

describe("sd shelf recoverability under fault injection", () => {
  it("crash between archive publish and worktree revert stays recoverable with no data loss", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("work");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });

      // Fail the worktree write that the post-archive revert performs, modeling
      // a crash after the shelf is durably published but before the tree is
      // restored.
      const real = getHostFs();
      const saved = await withFaultyFs(
        {
          writeFileSync: /* SAFETY: asserted as HostFs["writeFileSync"]. */ ((p, data, opts) => {
            if (isRuntimeString(p) && p.endsWith("a.txt")) {
              throw errno("EIO", "simulated worktree write failure");
            }
            return real.writeFileSync(p, data, opts);
          }) as HostFs["writeFileSync"],
        },
        () => r.runSd(["shelf", "save", src]),
      );

      // Save fails loudly instead of reporting a clean transform it did not
      // deliver.
      assert.equal(saved.status, 1, `expected save to fail loudly: ${saved.stdout}`);
      assert.match(`${saved.stdout}${saved.stderr}`, /not fully restored/);

      // The work is not lost: the archive is published (shelf exists) AND the
      // source change still holds the file, so the user can retry or discard.
      assert.equal(shelfIds(await r.runSd(["shelf", "list"])).length, 1, "published shelf must survive the failed revert");
      assert.ok(openCls(await r.runSd(["opened"])).includes(src), "source change must remain open after a failed revert");
    } finally {
      r.destroy();
    }
  });

  it("disk-full during archive write leaves no shelf and an untouched change", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("work");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });

      const real = getHostFs();
      const saved = await withFaultyFs(
        {
          createWriteStream: /* SAFETY: asserted as HostFs["createWriteStream"]. */ ((p, opts) => {
            if (isRuntimeString(p) && p.includes(".dpk")) {
              // Model a real streaming ENOSPC: the stream opens, then errors
              // mid-write, so writeArchive's out.on("error") wraps it as a
              // SodaError rather than an unexpected raw throw.
              const s = new Writable({ write: (_c, _e, cb) => cb() });
              process.nextTick(() => s.destroy(errno("ENOSPC", "no space left on device, write")));
              return s;
            }
            return real.createWriteStream(p, opts);
          }) as HostFs["createWriteStream"],
        },
        () => r.runSd(["shelf", "save", src]),
      );

      assert.equal(saved.status, 1, `expected save to fail on ENOSPC: ${saved.stdout}`);
      // No partial shelf, and the change plus working tree are exactly as before.
      assert.deepEqual(shelfIds(await r.runSd(["shelf", "list"])), [], "a failed archive write must leave no shelf");
      assert.ok(openCls(await r.runSd(["opened"])).includes(src), "the source change must be untouched");
      assert.equal(r.readFile("a.txt"), "shelved\n", "the working tree must be untouched after a failed save");
    } finally {
      r.destroy();
    }
  });

  it("a corrupt archive is refused on restore and never mutates the workspace", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("work");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const id = await idForSource(r, src);

      // Corrupt the published archive on disk.
      const p = shelfPath(repoWorkspaceDir(r.cwd), id);
      getHostFs().writeFileSync(p, Buffer.from("not a real dpk archive"));

      const restore = await r.runSd(["shelf", "restore", id]);
      assert.equal(restore.status, 1, `expected corrupt-archive restore to be refused: ${restore.stdout}`);

      // The refusal fires before any workspace mutation: the tree keeps its
      // post-save have-rev content and the target change gains no restored file.
      assert.equal(r.readFile("a.txt"), "base\n", "a refused restore must not write the workspace");
      assert.equal(openCls(await r.runSd(["opened"])).includes(src), false, "a refused restore must not reopen the change");
    } finally {
      r.destroy();
    }
  });

  it("concurrent saves of different changes both land with distinct ids", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"], ["b.txt", "base\n", "base"]] });
    try {
      const one = await r.newCl("one");
      const two = await r.newCl("two");
      await r.open("edit", ["a.txt"], { cl: one, content: "one-wip\n" });
      await r.open("edit", ["b.txt"], { cl: two, content: "two-wip\n" });

      const [sa, sb] = await Promise.all([r.runSd(["shelf", "save", one]), r.runSd(["shelf", "save", two])]);
      assert.equal(sa.status, 0, sa.stderr);
      assert.equal(sb.status, 0, sb.stderr);

      const ids = shelfIds(await r.runSd(["shelf", "list"])).sort();
      assert.equal(ids.length, 2, "both concurrent saves must produce a shelf");
      assert.notEqual(ids[0], ids[1], "concurrent mints must not collide");

      // Both one-way transforms completed: worktrees restored, both changes drained.
      assert.equal(r.readFile("a.txt"), "base\n");
      assert.equal(r.readFile("b.txt"), "base\n");
      const open = openCls(await r.runSd(["opened"]));
      assert.equal(open.includes(one), false);
      assert.equal(open.includes(two), false);
    } finally {
      r.destroy();
    }
  });

  it("restore refuses before any write when the target file carries real WIP", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("work");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const id = await idForSource(r, src);

      // Real WIP on the target: differs from both have-rev and the shelf.
      r.writeFile("a.txt", "local-wip\n");

      const restore = await r.runSd(["shelf", "restore", id]);
      assert.equal(restore.status, 1, `expected refusal against real WIP: ${restore.stdout}`);

      // The WIP is preserved and the shelf is left intact for a later retry.
      assert.equal(r.readFile("a.txt"), "local-wip\n", "refused restore must not clobber local WIP");
      assert.deepEqual(shelfIds(await r.runSd(["shelf", "list"])), [id], "refused restore must leave the shelf intact");
    } finally {
      r.destroy();
    }
  });
});
