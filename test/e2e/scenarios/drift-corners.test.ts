// E2E scenarios for D8 reconcile drift corner cases.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("drift / initial", () => {
  it("does not emit a drift warning on the first sd invocation", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assert.doesNotMatch(out.stderr, /drift|advanced|rewound|diverged|rewrite/i,
        `drift warning on first call: ${out.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / ff-rewound", () => {
  it("warns on stderr when HEAD has been reset --hard backward", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      // Prime workspace with current HEAD.
      await r.runSd(["change", "bootstrap"]);
      // Reset hard back to c1.
      const firstSha = r.runGit(["rev-list", "--max-parents=0", "HEAD"]).stdout.trim();
      r.runGit(["reset", "--hard", firstSha]);
      // Next sd call should warn on stderr (without failing).
      const next = await r.runSd(["change", "after-rewind"]);
      assert.equal(next.status, 0, next.stderr);
      assert.match(next.stderr, /rewound|rewind/i,
        `expected ff-rewound warning, got stderr=${JSON.stringify(next.stderr)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / rewrite (amend)", () => {
  it("warns on stderr when HEAD is amended in place", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.runSd(["change", "bootstrap"]);
      r.writeFile("b.txt", "b-amended\n");
      r.runGit(["add", "b.txt"]);
      r.runGit(["commit", "-q", "--amend", "--no-edit"]);
      const next = await r.runSd(["change", "after-rewrite"]);
      assert.equal(next.status, 0, next.stderr);
      assert.match(next.stderr, /rewrite|diverged|rewound/i,
        `expected rewrite warning, got stderr=${JSON.stringify(next.stderr)}`);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / branch switch with missing path", () => {
  it("classifies drift cleanly when an opened path doesn't exist on new HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      // Branch B adds extra.txt; opened against B; switch back to main.
      r.runGit(["checkout", "-qb", "feature"]);
      r.writeFile("extra.txt", "extra\n");
      r.runGit(["add", "extra.txt"]);
      r.runGit(["commit", "-qm", "add extra"]);
      await r.open("edit", ["extra.txt"]);
      r.runGit(["checkout", "-q", "-f", "main"]);
      // Now extra.txt is missing from HEAD AND from disk. sd opened MUST NOT
      // crash; should classify drift (branch-switch / rewrite) and still
      // surface the opened entry (or quietly drop with a warning).
      const next = await r.runSd(["opened"]);
      assert.notEqual(next.status, 2,
        `internal error on branch-switch drift: ${next.stderr}`);
      // Status 0 or 1 acceptable. Stderr should mention drift OR opened should
      // still list extra.txt with a hint.
      const combined = next.stderr + next.stdout;
      assert.match(combined, /extra\.txt|drift|diverged|rewrite|rewound|branch/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / detached HEAD", () => {
  it("handles detached HEAD via git checkout <sha> without crashing", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.runSd(["opened"]);
      const sha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["checkout", "-q", "--detach", sha]);
      const next = await r.runSd(["opened"]);
      assert.notEqual(next.status, 2, `internal error on detached HEAD: ${next.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / missing ref", () => {
  it("handles HEAD pointing at a deleted branch without crashing", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["opened"]);
      // Create a branch, switch to it, then delete its loose ref while HEAD
      // still points at it. readHeadDirect.resolveRefDirect should return null
      // and reconcile should classify cleanly.
      r.runGit(["checkout", "-qb", "vanish"]);
      const headSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      // Manually remove the loose ref while leaving HEAD pointing at it.
      const looseRef = path.join(r.cwd, ".git", "refs", "heads", "vanish");
      if (fs.existsSync(looseRef)) {
        fs.rmSync(looseRef);
      }
      const next = await r.runSd(["opened"]);
      // Two acceptable outcomes:
      //   (a) status 0 with maybe a drift warning, or
      //   (b) status 1 with a clear "HEAD unborn / missing ref" message.
      // Crash (status 2) is not acceptable.
      assert.notEqual(next.status, 2,
        `internal error on missing ref: ${next.stderr}`);
      void headSha;
    } finally {
      r.destroy();
    }
  });
});

describe("drift / packed refs", () => {
  it("resolves HEAD through packed-refs after git pack-refs --all", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      r.runGit(["pack-refs", "--all"]);
      // The loose ref for main is now removed; HEAD-resolution must follow
      // packed-refs.
      const out = await r.runSd(["opened"]);
      assert.notEqual(out.status, 2, `internal error with packed-refs: ${out.stderr}`);
      assert.equal(out.status, 0, `opened failed with packed-refs: ${out.stderr}`);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / corrupt state.json", () => {
  it("recovers from a corrupt state.json rather than crashing", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["change", "bootstrap"]); // creates state.json
      const statePath = r.workspaceStatePath();
      // Inject corruption.
      fs.writeFileSync(statePath, "{this is not json", "utf8");
      const out = await r.runSd(["opened"]);
      // It must NOT crash with internal error. It should either rebuild or
      // surface a clear error.
      assert.notEqual(out.status, 2, `internal error on corrupt state: ${out.stderr}`);
    } finally {
      r.destroy();
    }
  });
});
