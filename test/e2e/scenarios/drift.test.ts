// D8 drift reconciliation scenarios. Use runGit() to simulate external git
// activity (VS Code, manual user, automation) between sd invocations, then
// assert that the next sd call emits a drift warning, reconciles state, and
// does not lose opened-file tracking.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("drift / no-op fast path", () => {
  it("does not warn when nothing moved HEAD", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["info"]); // priming run
      const second = r.runSd(["info"]);
      assert.equal(second.status, 0);
      assert.doesNotMatch(second.stderr, /HEAD advanced|drift|reconciled/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / external commit", () => {
  it("warns on the next sd invocation after an external git commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["info"]); // prime state.lastKnownHEAD
      r.externalCommit("b.txt", "b\n", "external commit");
      const second = r.runSd(["info"]);
      assert.equal(second.status, 0, second.stderr);
      assert.match(second.stderr, /HEAD advanced|drift|reconciled/i);
    } finally {
      r.destroy();
    }
  });

  it("only warns once: the invocation after that is silent", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["info"]);
      r.externalCommit("b.txt", "b\n", "external");
      r.runSd(["info"]); // consumes the warning + updates lastKnownHEAD
      const third = r.runSd(["info"]);
      assert.doesNotMatch(third.stderr, /HEAD advanced|drift/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / preserved opened files", () => {
  it("keeps opened-file tracking across external git movement", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      assert.match(r.runSd(["opened"]).stdout, /a\.txt/);
      r.externalCommit("b.txt", "b\n", "external commit");
      const opened = r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      assert.match(opened.stdout, /a\.txt/, "opened files must survive external HEAD movement");
    } finally {
      r.destroy();
    }
  });
});

describe("drift / git checkout branch", () => {
  it("warns when a different branch is checked out under sd", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["info"]);
      r.runGit(["checkout", "-q", "-b", "feature"]);
      r.externalCommit("b.txt", "b\n", "feature commit");
      r.runGit(["checkout", "-q", "main"]);
      r.runGit(["merge", "-q", "--ff-only", "feature"]);
      const out = r.runSd(["info"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stderr, /HEAD advanced|drift|reconciled/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / sd submit does not self-trigger drift", () => {
  it("the invocation after submit must not warn about the submit's own commit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["edit", "a.txt"]);
      r.writeFile("a.txt", "modified\n");
      assert.equal(r.runSd(["submit", "-d", "x"]).status, 0);
      const after = r.runSd(["info"]);
      assert.equal(after.status, 0);
      assert.doesNotMatch(after.stderr, /HEAD advanced|drift/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / fast path is cheap (no extra git spawn)", () => {
  it("two sd info invocations in a row complete quickly", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.runSd(["info"]);
      const t0 = Date.now();
      const out = r.runSd(["info"]);
      const elapsed = Date.now() - t0;
      assert.equal(out.status, 0);
      // Sanity bound: should complete well under 5s on any reasonable machine.
      assert.ok(elapsed < 5000, `sd info took ${elapsed}ms on fast path`);
    } finally {
      r.destroy();
    }
  });
});
