// Self-heal contract: an opened entry whose pending change is already fully
// reflected in HEAD is retired on the next command (reconcile drift), while an
// entry that still represents real, un-landed work is preserved.
//
// This is the mechanism that makes a crashed `sd submit` recoverable, but it
// applies to any change that lands in git out of soda's normal cleanup path
// (e.g. a raw `git commit`).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { retireConsumedOpened } from "../../src/reconcile/selfHeal.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { readPending } from "../../src/workspace/pending.js";

async function openedFile(r: TestRepo, name: string): Promise<{ path?: string; cl?: string; action?: string } | undefined> {
  const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string; action?: string }> }> }; }. */ JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
    data: { changelists: Array<{ cl: string; files: Array<{ path?: string; action?: string }> }> };
  };
  return opened.data.changelists
    .flatMap((c) => c.files.map((f) => ({ ...f, cl: c.cl })))
    .find((f) => f.path === name);
}

describe("self-heal retires opened entries already consumed by HEAD", () => {
  it("scopes repair to the known command targets", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a1\n", "c1"], ["b.txt", "b1\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "a2\n" });
      await r.open("edit", ["b.txt"], { content: "b2\n" });
      r.runGit(["add", "a.txt", "b.txt"]);
      r.runGit(["commit", "-qm", "land both edits"]);

      const repaired = await retireConsumedOpened(
        repoWorkspaceDir(r.cwd),
        "main",
        r.cwd,
        [r.abs("a.txt")],
      );
      assert.deepEqual(repaired.removed.map((record) => record.depotPath), ["//depot/a.txt"]);
      const pending = readPending(repoWorkspaceDir(r.cwd), "main");
      const paths = Object.values(pending.changelists)
        .flatMap((changelist) => changelist.files)
        .map((file) => file.depotPath);
      assert.equal(paths.includes("//depot/a.txt"), false);
      assert.equal(paths.includes("//depot/b.txt"), true, "out-of-scope entries remain for a later command");
    } finally {
      r.destroy();
    }
  });

  it("retires an opened edit whose change landed in HEAD out of band", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["assign", "-c", "cl1", "a.txt"])).status, 0);
      assert.ok(await openedFile(r, "a.txt"), "a.txt is opened before the commit");

      // The edit lands in HEAD via a raw git commit (no sd cleanup runs).
      r.externalCommit("a.txt", "v2\n", "land the edit");
      assert.equal((await r.runSd(["change", "reconcile-edit"])).status, 0);

      assert.equal(
        await openedFile(r, "a.txt"),
        undefined,
        "a.txt must be retired once its edit is in HEAD",
      );
    } finally {
      r.destroy();
    }
  });

  it("retires an opened add once the path is committed to HEAD", async () => {
    const r = new TestRepo({ seed: [["base.txt", "b\n", "c1"]] });
    try {
      r.writeFile("new.txt", "n\n");
      assert.equal((await r.runSd(["opened"])).status, 0);
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["assign", "-c", "cl1", "new.txt"])).status, 0);
      assert.equal((await openedFile(r, "new.txt"))?.action ?? "add", "add");

      r.externalCommit("new.txt", "n\n", "land the add");
      assert.equal((await r.runSd(["change", "reconcile-add"])).status, 0);

      assert.equal(
        await openedFile(r, "new.txt"),
        undefined,
        "new.txt must be retired once it is tracked in HEAD",
      );
    } finally {
      r.destroy();
    }
  });

  it("retires an opened delete once the deletion is committed to HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "c1"]] });
    try {
      fs.rmSync(path.join(r.cwd, "a.txt"));
      assert.equal((await r.runSd(["opened"])).status, 0);
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["assign", "-c", "cl1", "a.txt"])).status, 0);
      assert.equal((await openedFile(r, "a.txt"))?.action, "delete");

      // Commit the deletion via raw git.
      r.runGit(["rm", "a.txt"]);
      r.runGit(["commit", "-qm", "land the delete"]);
      assert.equal((await r.runSd(["change", "reconcile-delete"])).status, 0);

      assert.equal(
        await openedFile(r, "a.txt"),
        undefined,
        "a.txt must be retired once the deletion is in HEAD",
      );
    } finally {
      r.destroy();
    }
  });

  it("prunes an emptied named CL when self-heal retires its last consumed entry", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "c1"]] });
    try {
      const cl = await r.newCl("cl1");
      await r.open("edit", ["a.txt"], { content: "v2\n", cl });
      r.externalCommit("a.txt", "v2\n", "land the edit");

      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.equal(opened.data.changelists.some((c) => c.cl === cl), false, "emptied named CL should be pruned after self-heal");
    } finally {
      r.destroy();
    }
  });
});

describe("self-heal preserves entries that still represent real work", () => {
  it("preserves an opened-but-unchanged edit when HEAD advances for another file", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "c1"], ["b.txt", "b1\n", "c1"]] });
    try {
      // Open a.txt for edit, promote to cl1, then restore the worktree so it is
      // byte-identical to HEAD: the promoted entry must survive (git-restore
      // survival contract) and stay opened even after HEAD moves elsewhere.
      await r.open("edit", ["a.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["assign", "-c", "cl1", "a.txt"])).status, 0);
      r.runGit(["checkout", "--", "a.txt"]);

      // Advance HEAD via an unrelated file so reconcile sees drift.
      r.externalCommit("b.txt", "b2\n", "unrelated change");

      assert.ok(await openedFile(r, "a.txt"), "an unchanged-at-HEAD opened edit must stay opened");
    } finally {
      r.destroy();
    }
  });

  it("preserves a pending edit that still differs from HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "c1"], ["b.txt", "b1\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["assign", "-c", "cl1", "a.txt"])).status, 0);

      r.externalCommit("b.txt", "b2\n", "unrelated change");

      assert.ok(await openedFile(r, "a.txt"), "a still-divergent opened edit must stay opened");
    } finally {
      r.destroy();
    }
  });

  it("preserves a pending add not yet in HEAD", async () => {
    const r = new TestRepo({ seed: [["base.txt", "b\n", "c1"]] });
    try {
      r.writeFile("new.txt", "n\n");
      assert.equal((await r.runSd(["opened"])).status, 0);
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["assign", "-c", "cl1", "new.txt"])).status, 0);

      r.externalCommit("base.txt", "b2\n", "unrelated change");

      assert.ok(await openedFile(r, "new.txt"), "a genuinely new pending add must stay opened");
    } finally {
      r.destroy();
    }
  });
});
