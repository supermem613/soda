// D8 drift reconciliation scenarios. Use runGit() to simulate external git
// activity (VS Code, manual user, automation) between sd invocations, then
// assert that the next sd call reconciles state silently on benign
// fast-forward advances and warns loudly only when something genuinely risky
// happened (HEAD rewound, history rewritten, branch diverged, unborn HEAD).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("drift / no-op fast path", () => {
  it("does not warn when nothing moved HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["status"]); // priming run
      const second = await r.runSd(["status"]);
      assert.equal(second.status, 0);
      assert.doesNotMatch(second.stderr, /HEAD advanced|drift|reconciled/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / external commit (ff-advanced, silent)", () => {
  it("is silent on the next sd invocation after an external ff-only git commit", { skip: skipAll }, async () => {
    // Why silent: ff-advance is the common case (someone did `git pull` or
    // committed in another window). Soda has already auto-refreshed
    // lastKnownHEAD by the time this assertion runs. There is nothing the
    // user needs to do, so we do not pollute stderr.
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["opened"]); // prime state.lastKnownHEAD through a reconciling command
      r.externalCommit("b.txt", "b\n", "external commit");
      const second = await r.runSd(["opened"]);
      assert.equal(second.status, 0, second.stderr);
      assert.doesNotMatch(second.stderr, /HEAD advanced|drift|reconciled/i, "ff-advance must be silent");
      // sd sync hint must never appear: sync is a network op, not a state refresh.
      assert.doesNotMatch(second.stderr, /sd sync/i, "must not suggest sd sync after ff-advance");
    } finally {
      r.destroy();
    }
  });

  it("stays silent on subsequent invocations too", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["opened"]);
      r.externalCommit("b.txt", "b\n", "external");
      const second = await r.runSd(["opened"]);
      const third = await r.runSd(["opened"]);
      assert.doesNotMatch(second.stderr, /HEAD advanced|drift/i);
      assert.doesNotMatch(third.stderr, /HEAD advanced|drift/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / preserved opened files", () => {
  it("keeps opened-file tracking across external git movement", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]);
      assert.match((await r.runSd(["opened"])).stdout, /a\.txt/);
      r.externalCommit("b.txt", "b\n", "external commit");
      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, opened.stderr);
      assert.match(opened.stdout, /a\.txt/, "opened files must survive external HEAD movement");
    } finally {
      r.destroy();
    }
  });
});

describe("drift / ff-only merge of side branch (silent)", () => {
  it("is silent when a side branch ff-merges back into main", { skip: skipAll }, async () => {
    // Net effect on main is an ff-advance, so this is still benign.
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["opened"]);
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/feature", baseSha]);
      r.runGit(["checkout", "-q", "feature"]);
      r.externalCommit("b.txt", "b\n", "feature commit");
      r.runGit(["checkout", "-q", "main"]);
      r.runGit(["merge", "-q", "--ff-only", "feature"]);
      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      assert.doesNotMatch(out.stderr, /HEAD advanced|drift|reconciled/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / ff-rewound (warns)", () => {
  it("warns when HEAD is reset backward to an earlier commit", { skip: skipAll }, async () => {
    // ff-rewound is risky: opened-file refs may reference state that no
    // longer exists in history. The user needs to know before they submit.
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const firstSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.externalCommit("b.txt", "b\n", "second");
      await r.runSd(["change", "bootstrap"]); // prime lastKnownHEAD at the new tip
      r.runGit(["reset", "--hard", firstSha]);
      const after = await r.runSd(["change", "after-rewind"]);
      assert.equal(after.status, 0, after.stderr);
      assert.match(after.stderr, /rewound|drift/i, "ff-rewound must warn");
      assert.doesNotMatch(after.stderr, /sd sync/i, "rewound message must not suggest sd sync");
    } finally {
      r.destroy();
    }
  });
});

describe("drift / branch switch with divergence (warns)", () => {
  it("warns when HEAD jumps sideways onto a divergent branch", { skip: skipAll }, async () => {
    // Real divergence: not an ancestor in either direction. Pending edits
    // would land on the wrong line of history if the user submits.
    const r = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const baseSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/heads/feature", baseSha]);
      r.runGit(["checkout", "-q", "feature"]);
      r.externalCommit("f.txt", "f\n", "feature only");
      r.runGit(["checkout", "-q", "main"]);
      r.externalCommit("m.txt", "m\n", "main only");
      await r.runSd(["change", "bootstrap"]); // prime lastKnownHEAD at main tip
      r.runGit(["checkout", "-q", "feature"]);
      const out = await r.runSd(["change", "after-divergence"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stderr, /diverged|rewrite|drift/i, "divergent branch switch must warn");
      assert.doesNotMatch(out.stderr, /sd sync/i, "divergence message must not suggest sd sync");
    } finally {
      r.destroy();
    }
  });
});

describe("drift / sd submit does not self-trigger drift", () => {
  it("the invocation after submit must not warn about the submit's own commit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "modified\n" });
      assert.equal((await r.runSd(["submit", "-d", "x"])).status, 0);
      const after = await r.runSd(["status"]);
      assert.equal(after.status, 0);
      assert.doesNotMatch(after.stderr, /HEAD advanced|drift/i);
    } finally {
      r.destroy();
    }
  });
});

describe("drift / fast path is cheap (no extra git spawn)", () => {
  it("two sd status invocations in a row complete quickly", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.runSd(["status"]);
      const t0 = Date.now();
      const out = await r.runSd(["status"]);
      const elapsed = Date.now() - t0;
      assert.equal(out.status, 0);
      // Sanity bound: should complete well under 5s on any reasonable machine.
      assert.ok(elapsed < 5000, `sd status took ${elapsed}ms on fast path`);
    } finally {
      r.destroy();
    }
  });
});
