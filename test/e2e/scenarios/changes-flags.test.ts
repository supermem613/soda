// E2E scenarios for sd changes flag matrix: -m, -u, -s.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("changes / -m and -u", () => {
  it("respects -m count limit", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
        ["c.txt", "c\n", "c3"],
      ],
    });
    try {
      const out = r.runSd(["changes", "-m", "2"]);
      assert.equal(out.status, 0, out.stderr);
      const lines = out.stdout.trim().split(/\r?\n/).filter((l) => /^Change /.test(l));
      assert.equal(lines.length, 2, `expected 2 lines, got ${lines.length}: ${out.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("filters by -u <author-substring>", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      // Set a distinctive identity for one of the commits.
      r.runGit(["config", "user.name", "Alice Author"]);
      r.runGit(["config", "user.email", "alice@example.test"]);
      r.writeFile("a.txt", "a2\n");
      r.runGit(["commit", "-aqm", "alice change"]);

      r.runGit(["config", "user.name", "Bob Other"]);
      r.runGit(["config", "user.email", "bob@example.test"]);
      r.writeFile("a.txt", "a3\n");
      r.runGit(["commit", "-aqm", "bob change"]);

      const all = r.runSd(["changes"]);
      assert.match(all.stdout, /alice change/);
      assert.match(all.stdout, /bob change/);

      const onlyAlice = r.runSd(["changes", "-u", "alice"]);
      assert.equal(onlyAlice.status, 0, onlyAlice.stderr);
      assert.match(onlyAlice.stdout, /alice change/);
      assert.doesNotMatch(onlyAlice.stdout, /bob change/);
    } finally {
      r.destroy();
    }
  });
});

describe("changes / -s pending", () => {
  it("lists pending CLs from the sidecar when -s pending is set", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      const sideCl = r.newCl("my side work");
      r.runSd(["edit", "-c", sideCl, "a.txt"]);

      const out = r.runSd(["changes", "-s", "pending"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\*pending\*/, `expected pending marker: ${out.stdout}`);
      assert.match(out.stdout, /my side work/);
      assert.match(out.stdout, new RegExp(sideCl.replace(/\./g, "\\.")));
    } finally {
      r.destroy();
    }
  });

  it("submitted is the default for -s", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSd(["changes"]);
      assert.equal(out.status, 0, out.stderr);
      // No pending marker, since we never opened anything.
      assert.doesNotMatch(out.stdout, /\*pending\*/);
    } finally {
      r.destroy();
    }
  });
});
