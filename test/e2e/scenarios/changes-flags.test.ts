// E2E scenarios for sd changes flag matrix: -m, -u.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type JsonRecord = Record<string, unknown>;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonRecord[] } {
  return JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonRecord[] };
}

function data(stdout: string): JsonRecord[] {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "changes");
  assert.ok(Array.isArray(json.data));
  return json.data;
}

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
      assert.equal(data(out.stdout).length, 2, `expected 2 changes: ${out.stdout}`);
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
      const allDescriptions = data(all.stdout).map((record) => record.description);
      assert.ok(allDescriptions.includes("alice change"));
      assert.ok(allDescriptions.includes("bob change"));

      const onlyAlice = r.runSd(["changes", "-u", "alice"]);
      assert.equal(onlyAlice.status, 0, onlyAlice.stderr);
      const onlyAliceDescriptions = data(onlyAlice.stdout).map((record) => record.description);
      assert.ok(onlyAliceDescriptions.includes("alice change"));
      assert.ok(!onlyAliceDescriptions.includes("bob change"));
    } finally {
      r.destroy();
    }
  });
});
