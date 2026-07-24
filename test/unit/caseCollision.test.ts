import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { parseCaseCollisions } from "../../src/git/caseCollision.js";

describe("parseCaseCollisions", () => {
  it("groups case-only duplicate tracked paths in the same directory", () => {
    const collisions = parseCaseCollisions([
      { path: "dir/README.md", blob: "aaa" },
      { path: "dir/readme.md", blob: "bbb" },
      { path: "dir/other.txt", blob: "ccc" },
    ]);
    assert.equal(collisions.length, 1, "one collision group expected");
    assert.equal(collisions[0].dir, "dir");
    assert.deepEqual(
      collisions[0].variants.map((v) => v.path).sort(),
      ["dir/README.md", "dir/readme.md"],
    );
    assert.deepEqual(
      collisions[0].variants.map((v) => v.blob).sort(),
      ["aaa", "bbb"],
    );
  });

  it("returns no collision when all paths differ beyond case", () => {
    const collisions = parseCaseCollisions([
      { path: "a.txt", blob: "1" },
      { path: "b.txt", blob: "2" },
    ]);
    assert.equal(collisions.length, 0);
  });
});
