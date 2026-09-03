import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { parseFileLineHistory } from "../../src/git/lineHistory.js";

describe("file line history parser", () => {
  it("parses parents, normalizes line endings, and permits an empty merge diff", () => {
    const parentA = "a".repeat(40);
    const parentB = "b".repeat(40);
    const merge = "c".repeat(40);
    const child = "d".repeat(40);
    const stdout = [
      "",
      merge,
      `${parentA} ${parentB}`,
      "2026-09-03T12:00:00-04:00",
      "merge",
      "\r\n",
      child,
      merge,
      "2026-09-03T12:01:00-04:00",
      "edit",
      "\r\n\r\ndiff --git a/a.txt b/a.txt\r\n-old\r\n+new\r\n",
    ].join("\0");

    assert.deepEqual(parseFileLineHistory(stdout), [
      {
        cl: merge,
        parents: [parentA, parentB],
        date: "2026-09-03T12:00:00-04:00",
        description: "merge",
        diff: "",
      },
      {
        cl: child,
        parents: [merge],
        date: "2026-09-03T12:01:00-04:00",
        description: "edit",
        diff: "diff --git a/a.txt b/a.txt\n-old\n+new\n",
      },
    ]);
  });

  it("rejects incomplete framing and invalid commit metadata", () => {
    assert.throws(
      () => parseFileLineHistory(`\0${"a".repeat(40)}\0`),
      /invalid record framing/,
    );
    assert.throws(
      () => parseFileLineHistory(["", "not-a-sha", "", "2026-09-03T12:00:00Z", "subject", "\n"].join("\0")),
      /invalid commit metadata/,
    );
  });
});
