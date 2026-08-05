import { test } from "node:test";
import assert from "node:assert/strict";
import { renderReviewFrame } from "../../src/tdiff/frame.js";
import { terminalCommand } from "../../src/tdiff/terminal.js";

const diff = [
  "@@ -1,18 +1,18 @@",
  ...Array.from({ length: 8 }, (_, index) => ` line ${index + 1}`),
  "-old changed line",
  "+new changed line",
  ...Array.from({ length: 9 }, (_, index) => ` line ${index + 10}`),
].join("\n");

test("tdiff scrolls the selected diff and renders colored overview marks with a viewport thumb", () => {
  const records = [{ kind: "file" as const, path: "long.ts", action: "edit", diff }];
  const top = renderReviewFrame(records, { width: 100, height: 10, scrollOffset: 0 });
  const lower = renderReviewFrame(records, { width: 100, height: 10, scrollOffset: 8 });

  assert.match(top.lines.join("\n"), /line 1/);
  assert.doesNotMatch(top.lines.join("\n"), /line 18/);
  assert.match(lower.lines.join("\n"), /changed line|line 1[0-8]/);
  assert.ok(lower.maxScroll > 0);
  assert.equal(lower.scrollOffset, 8);
  assert.ok(lower.rows.some((row) => row.some((segment) => segment.style === "scroll-delete")));
  assert.ok(lower.rows.some((row) => row.some((segment) => segment.style === "scroll-add")));
  assert.ok(lower.rows.some((row) => row.some((segment) => segment.style === "scroll-thumb")));

  assert.equal(terminalCommand("DOWN"), "scrollDown");
  assert.equal(terminalCommand("UP"), "scrollUp");
  assert.equal(terminalCommand("PAGE_DOWN"), "pageDown");
  assert.equal(terminalCommand("PAGE_UP"), "pageUp");
});
