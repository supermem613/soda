// Revert restores a file from its recorded have-revision, then compares the
// result against HEAD so it can warn that the restored bytes are already behind.
// The two sides of that comparison take different paths: when the have-revision
// is the blob HEAD already holds, the restored bytes are by construction what
// HEAD would check out and no HEAD read is needed, so both sides are pinned here.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; data: JsonRecord[] } {
  return JSON.parse(res.stdout);
}

function warnings(res: { stdout: string }): string[] {
  return json(res)
    .data.map((record) => record.warning)
    .filter((warning): warning is string => isRuntimeString(warning));
}

describe("revert / stale HEAD reporting", () => {
  it("warns that restored content is behind HEAD when the have-revision names an older blob", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "seed"]] });
    try {
      const v1Blob = r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim();
      // HEAD moves on before the edit is opened, so reconcile has nothing to
      // carry and the have-revision below is genuinely behind HEAD.
      r.externalCommit("a.txt", "v3\n", "external advance");

      const edit = await r.open("edit", ["a.txt"], { content: "v2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const pending = r.readPending();
      const entry = Object.values(pending.changelists)
        .flatMap((cl) => cl.files)
        .find((file) => file.depotPath.endsWith("a.txt"));
      if (!entry) {
        throw new Error("expected pending entry for a.txt");
      }
      entry.haveRev = v1Blob;
      r.writePendingRaw(JSON.stringify(pending, null, 2));

      const rev = await r.runSd(["revert", "-a"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(json(rev).ok, true);

      // Revert restores the recorded have-revision, not current HEAD.
      assert.equal(r.readFile("a.txt"), "v1\n");
      assert.ok(
        warnings(rev).some((w) => w.includes("a.txt") && w.includes("differs from HEAD")),
        `expected a stale-HEAD warning naming a.txt, got: ${JSON.stringify(warnings(rev))}`,
      );
    } finally {
      r.destroy();
    }
  });

  it("restores cleanly with no stale-HEAD warning when the have-revision is the blob HEAD holds", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "seed"]] });
    try {
      const edit = await r.open("edit", ["a.txt"], { content: "v2\n" });
      assert.equal(edit.status, 0, edit.stderr);

      const rev = await r.runSd(["revert", "-a"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(json(rev).ok, true);

      assert.equal(r.readFile("a.txt"), "v1\n");
      assert.deepEqual(warnings(rev), []);
    } finally {
      r.destroy();
    }
  });

  it("restores every file and warns only for the one behind HEAD in a multi-file revert", async () => {
    const r = new TestRepo({
      seed: [
        ["x.txt", "x1\n", "seed x"],
        ["y.txt", "y1\n", "seed y"],
        ["z.txt", "z1\n", "seed z"],
      ],
    });
    try {
      const y1Blob = r.runGit(["rev-parse", "HEAD:y.txt"]).stdout.trim();
      r.externalCommit("y.txt", "y9\n", "external advance");

      for (const rel of ["x.txt", "y.txt", "z.txt"]) {
        const edit = await r.open("edit", [rel], { content: "edited\n" });
        assert.equal(edit.status, 0, edit.stderr);
      }

      // Only y.txt is pinned behind HEAD; the batched HEAD lookup must keep the
      // per-path answers distinct.
      const pending = r.readPending();
      const entry = Object.values(pending.changelists)
        .flatMap((cl) => cl.files)
        .find((file) => file.depotPath.endsWith("y.txt"));
      if (!entry) {
        throw new Error("expected pending entry for y.txt");
      }
      entry.haveRev = y1Blob;
      r.writePendingRaw(JSON.stringify(pending, null, 2));

      const rev = await r.runSd(["revert", "-a"]);
      assert.equal(rev.status, 0, rev.stderr);

      assert.equal(r.readFile("x.txt"), "x1\n");
      assert.equal(r.readFile("y.txt"), "y1\n");
      assert.equal(r.readFile("z.txt"), "z1\n");

      const stale = warnings(rev).filter((w) => w.includes("differs from HEAD"));
      assert.equal(stale.length, 1, `expected exactly one stale warning, got: ${JSON.stringify(stale)}`);
      assert.ok(stale[0].includes("y.txt"), `stale warning should name y.txt, got: ${stale[0]}`);
    } finally {
      r.destroy();
    }
  });
});
