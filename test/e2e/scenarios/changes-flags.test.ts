// E2E scenarios for sd history submitted-tail flags.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface HistoryPayload {
  ok: boolean;
  command: string;
  data?: { submitted?: Array<Record<string, unknown>> };
}

function parseJson(stdout: string): HistoryPayload {
  return JSON.parse(stdout) as HistoryPayload;
}

function submitted(stdout: string): Array<Record<string, unknown>> {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "history");
  assert.ok(Array.isArray(json.data?.submitted));
  return json.data.submitted;
}

describe("history submitted tail / -m", () => {
  it("respects -m count limit", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
        ["c.txt", "c\n", "c3"],
      ],
    });
    try {
      const out = await r.runSd(["history", "-m", "2"]);
      assert.equal(out.status, 0, out.stderr);
      assert.equal(submitted(out.stdout).length, 2, `expected 2 submitted commits: ${out.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("does not filter history by the old -u author option", { skip: skipAll }, async () => {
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

      const all = await r.runSd(["history"]);
      const allDescriptions = submitted(all.stdout).map((record) => record.description);
      assert.ok(allDescriptions.includes("alice change"));
      assert.ok(allDescriptions.includes("bob change"));

      const filtered = await r.runSd(["history", "-u", "alice"]);
      assert.equal(filtered.status, 0, filtered.stderr);
      const filteredDescriptions = submitted(filtered.stdout).map((record) => record.description);
      assert.ok(filteredDescriptions.includes("alice change"));
      assert.ok(filteredDescriptions.includes("bob change"));
    } finally {
      r.destroy();
    }
  });
});
