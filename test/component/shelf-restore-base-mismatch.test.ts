import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { data: JsonRecord[]; error?: string } {
  return JSON.parse(res.stdout);
}

async function idForSource(r: TestRepo, sourceCl: string): Promise<string> {
  const listed = json(await r.runSd(["shelf", "list"]));
  const row = listed.data.find((e) => e.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}: ${JSON.stringify(listed.data)}`);
  return row.id as string;
}

function durableConflicts(r: TestRepo): string | undefined {
  const conflictsPath = path.join(r.workspaceWorktreeDir(), "conflicts.json");
  return fs.existsSync(conflictsPath) ? fs.readFileSync(conflictsPath, "utf8") : undefined;
}

describe("sd shelf restore merges against the current HEAD", () => {
  it("does not resurrect base lines removed after shelf save", async () => {
    const r = new TestRepo({ seed: [["f.txt", "alpha\nbeta\ngamma\n", "seed f"]] });
    try {
      const src = await r.newCl("resurrection-src");
      await r.open("edit", ["f.txt"], { cl: src, content: "ALPHA\nbeta\ngamma\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);

      await r.runSd(["revert", "-c", src, "f.txt"]);
      r.runGit(["checkout", "--", "f.txt"]);
      r.writeFile("f.txt", "alpha\nbeta\n");
      r.runGit(["add", "f.txt"]);
      r.runGit(["commit", "-qm", "remove gamma after shelf save"]);

      const dst = await r.newCl("resurrection-dst");
      const restored = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(restored.status, 0, restored.stderr);
      assert.equal(
        r.readFile("f.txt"),
        "ALPHA\nbeta\n",
        "restore must merge the shelf with current HEAD and must not resurrect gamma",
      );
    } finally {
      r.destroy();
    }
  });

  it("merges non-overlapping shelf and HEAD edits", async () => {
    const r = new TestRepo({ seed: [["f.txt", "a\nb\nc\n", "seed f"]] });
    try {
      const src = await r.newCl("nonoverlap-src");
      await r.open("edit", ["f.txt"], { cl: src, content: "A\nb\nc\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);

      await r.runSd(["revert", "-c", src, "f.txt"]);
      r.runGit(["checkout", "--", "f.txt"]);
      r.writeFile("f.txt", "a\nb\nC\n");
      r.runGit(["add", "f.txt"]);
      r.runGit(["commit", "-qm", "edit non-overlapping HEAD line"]);

      const dst = await r.newCl("nonoverlap-dst");
      const restored = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(restored.status, 0, restored.stderr);
      assert.equal(r.readFile("f.txt"), "A\nb\nC\n", "non-overlapping edits must both survive restore");
    } finally {
      r.destroy();
    }
  });

  it("keeps the base-match fast path restoring the shelved WIP", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed f"]] });
    try {
      const src = await r.newCl("base-match-src");
      await r.open("edit", ["f.txt"], { cl: src, content: "WIP\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);

      await r.runSd(["revert", "-c", src, "f.txt"]);
      r.runGit(["checkout", "--", "f.txt"]);

      const dst = await r.newCl("base-match-dst");
      const restored = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(restored.status, 0, restored.stderr);
      assert.equal(r.readFile("f.txt"), "WIP\n");
    } finally {
      r.destroy();
    }
  });

  it("refuses a dirty WIP after HEAD advances and keeps the shelf", async () => {
    const r = new TestRepo({ seed: [["f.txt", "base\n", "seed f"]] });
    try {
      const src = await r.newCl("dirty-src");
      await r.open("edit", ["f.txt"], { cl: src, content: "shelved\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const shelfId = await idForSource(r, src);

      await r.runSd(["revert", "-c", src, "f.txt"]);
      r.runGit(["checkout", "--", "f.txt"]);
      r.writeFile("f.txt", "HEAD advance\n");
      r.runGit(["add", "f.txt"]);
      r.runGit(["commit", "-qm", "advance HEAD before dirty restore"]);

      r.writeFile("f.txt", "unrelated dirty WIP\n");
      const dst = await r.newCl("dirty-dst");
      const restored = await r.runSd(["shelf", "restore", shelfId, "-c", dst]);
      assert.notEqual(restored.status, 0, "restore must refuse an unrelated dirty WIP");
      assert.match(json(restored).error ?? restored.stderr, /differs|dirty|local|refus/i);
      assert.equal(r.readFile("f.txt"), "unrelated dirty WIP\n");
      assert.equal(await idForSource(r, src), shelfId, "refused restore must leave the shelf available");
    } finally {
      r.destroy();
    }
  });

  it("handles a clean merge and a conflict atomically for a multi-file shelf", async () => {
    const r = new TestRepo({
      seed: [
        ["clean.txt", "a\nb\nc\n", "seed clean"],
        ["conflict.txt", "base\n", "seed conflict"],
      ],
    });
    try {
      const src = await r.newCl("atomic-src");
      await r.open("edit", ["clean.txt"], { cl: src, content: "A\nb\nc\n" });
      await r.open("edit", ["conflict.txt"], { cl: src, content: "shelf\n" });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const shelfId = await idForSource(r, src);

      await r.runSd(["revert", "-c", src, "clean.txt"]);
      await r.runSd(["revert", "-c", src, "conflict.txt"]);
      r.runGit(["checkout", "--", "clean.txt", "conflict.txt"]);
      r.writeFile("clean.txt", "a\nb\nC\n");
      r.writeFile("conflict.txt", "HEAD\n");
      r.runGit(["add", "clean.txt", "conflict.txt"]);
      r.runGit(["commit", "-qm", "advance one file cleanly and one conflicting file"]);

      const dst = await r.newCl("atomic-dst");
      const restored = await r.runSd(["shelf", "restore", shelfId, "-c", dst]);
      if (restored.status === 0) {
        const conflicts = durableConflicts(r);
        assert.ok(
          conflicts && conflicts.includes("conflict.txt"),
          "a successful partial restore must record conflict.txt in durable conflicts.json",
        );
        assert.equal(r.readFile("clean.txt"), "A\nb\nC\n", "the clean-merge path must be applied with conflicts recorded");
      } else {
        assert.equal(r.readFile("clean.txt"), "a\nb\nC\n", "a refused restore must not half-apply the clean path");
        assert.equal(r.readFile("conflict.txt"), "HEAD\n", "a refused restore must not half-apply the conflict path");
        assert.equal(await idForSource(r, src), shelfId, "a refused atomic restore must keep the shelf");
      }
    } finally {
      r.destroy();
    }
  });

  it("does not silently wipe HEAD content when restoring a shelved delete", async () => {
    const r = new TestRepo({ seed: [["delete.txt", "base\n", "seed delete"]] });
    try {
      const src = await r.newCl("delete-src");
      await r.open("delete", ["delete.txt"], { cl: src });
      assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
      const shelfId = await idForSource(r, src);

      await r.runSd(["revert", "-c", src, "delete.txt"]);
      r.runGit(["checkout", "--", "delete.txt"]);
      r.writeFile("delete.txt", "HEAD edit\n");
      r.runGit(["add", "delete.txt"]);
      r.runGit(["commit", "-qm", "edit file after shelved delete"]);

      const dst = await r.newCl("delete-dst");
      const restored = await r.runSd(["shelf", "restore", shelfId, "-c", dst]);
      const conflicts = durableConflicts(r);
      if (restored.status !== 0) {
        assert.equal(r.exists("delete.txt"), true, "a refused delete restore must preserve HEAD content");
        assert.equal(r.readFile("delete.txt"), "HEAD edit\n");
        assert.equal(await idForSource(r, src), shelfId, "a refused delete restore must keep the shelf");
      } else if (!r.exists("delete.txt") || r.readFile("delete.txt") !== "HEAD edit\n") {
        assert.ok(
          conflicts && conflicts.includes("delete.txt"),
          "a delete restore that changes HEAD content must leave a durable conflict record",
        );
      }
    } finally {
      r.destroy();
    }
  });

    it("dry-runs a merge plan without writing or consuming the shelf", async () => {
      const r = new TestRepo({ seed: [["f.txt", "alpha\nbeta\ngamma\n", "seed f"]] });
      try {
        const src = await r.newCl("dry-src");
        await r.open("edit", ["f.txt"], { cl: src, content: "ALPHA\nbeta\ngamma\n" });
        assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
        const shelfId = await idForSource(r, src);

        await r.runSd(["revert", "-c", src, "f.txt"]);
        r.runGit(["checkout", "--", "f.txt"]);
        r.writeFile("f.txt", "alpha\nbeta\n");
        r.runGit(["add", "f.txt"]);
        r.runGit(["commit", "-qm", "remove gamma before dry-run"]);

        const preview = await r.runSd(["shelf", "restore", shelfId, "-n", "-d", "show plan"]);
        assert.equal(preview.status, 0, preview.stderr);
        const body = JSON.parse(preview.stdout);
        const row = Array.isArray(body.data) ? body.data[0] : body.data;
        assert.equal(row.dryRun, true);
        assert.equal(row.explain, true);
        assert.ok(Array.isArray(row.plan) && row.plan.length === 1);
        assert.equal(row.plan[0].outcome, "clean-write");
        assert.match(String(row.plan[0].reason ?? ""), /planned clean-write/);
        assert.equal(r.readFile("f.txt"), "alpha\nbeta\n", "dry-run must not write the worktree");
        assert.equal(await idForSource(r, src), shelfId, "dry-run must keep the shelf");
      } finally {
        r.destroy();
      }
    });

    it("requires -n when -d is passed", async () => {
      const r = new TestRepo({ seed: [["f.txt", "base\n", "seed f"]] });
      try {
        const src = await r.newCl("explain-src");
        await r.open("edit", ["f.txt"], { cl: src, content: "WIP\n" });
        assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
        const shelfId = await idForSource(r, src);
        const refused = await r.runSd(["shelf", "restore", shelfId, "-d", "no dry-run"]);
        assert.notEqual(refused.status, 0);
        assert.match(json(refused).error ?? refused.stderr, /-d.*requires -n|requires -n/i);
        assert.equal(await idForSource(r, src), shelfId);
      } finally {
        r.destroy();
      }
    });

    it("force-restores whole-file shelved WIP instead of merging", async () => {
      const r = new TestRepo({ seed: [["f.txt", "alpha\nbeta\ngamma\n", "seed f"]] });
      try {
        const src = await r.newCl("force-src");
        await r.open("edit", ["f.txt"], { cl: src, content: "ALPHA\nbeta\ngamma\n" });
        assert.equal((await r.runSd(["shelf", "save", src])).status, 0);
        const shelfId = await idForSource(r, src);

        await r.runSd(["revert", "-c", src, "f.txt"]);
        r.runGit(["checkout", "--", "f.txt"]);
        r.writeFile("f.txt", "alpha\nbeta\n");
        r.runGit(["add", "f.txt"]);
        r.runGit(["commit", "-qm", "remove gamma before force restore"]);

        const dst = await r.newCl("force-dst");
        const restored = await r.runSd(["shelf", "restore", shelfId, "-c", dst, "-f"]);
        assert.equal(restored.status, 0, restored.stderr);
        assert.equal(
          r.readFile("f.txt"),
          "ALPHA\nbeta\ngamma\n",
          "-f must take the shelved whole-file body, including lines removed on the new base",
        );
      } finally {
        r.destroy();
      }
    });
  });
