import assert from "node:assert/strict";
import test from "node:test";
import { formatRelativeDue } from "../src/ui/statusView.ts";

test("status due times stay compact and relative", () => {
  const now = 1_000_000;
  assert.equal(formatRelativeDue(now, now), "now");
  assert.equal(formatRelativeDue(now + 1, now), "in 1m");
  assert.equal(formatRelativeDue(now + 5 * 60_000, now), "in 5m");
});
