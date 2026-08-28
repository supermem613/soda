// Component scenarios for sd history submitted-tail flags.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

interface HistoryPayload {
  ok: boolean;
  command: string;
  data?: { submitted?: Array<JsonObject> };
}

function parseJson(stdout: string): HistoryPayload {
  return /* SAFETY: asserted as HistoryPayload. */ JSON.parse(stdout) as HistoryPayload;
}

function submitted(stdout: string): Array<JsonObject> {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "history");
  assert.ok(Array.isArray(json.data?.submitted));
  return json.data.submitted;
}

describe("history submitted tail / -m", () => {
  it("returns submitted history without an author filter", async () => {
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
    } finally {
      r.destroy();
    }
  });
});
