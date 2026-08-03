import assert from "node:assert/strict";
import test from "node:test";

import { normalizeOutput } from "../support/contractCoverage.js";

test("redacts full object ids in output", () => {
  assert.equal(
    normalizeOutput("commit 0123456789abcdef0123456789abcdef01234567"),
    "commit <oid>",
  );
});

test("redacts abbreviated object ids in commit summaries", () => {
  assert.equal(
    normalizeOutput("[main (root-commit) 3f2a1bc]"),
    "[main (root-commit) <oid>]",
  );
});

test("redacts both abbreviated object ids in merge output", () => {
  assert.equal(
    normalizeOutput("Updating abc1234..def5678"),
    "Updating <oid>..<oid>",
  );
});

test("keeps absolute paths redacted", () => {
  assert.equal(
    normalizeOutput(String.raw`written to C:\temp\soda-run\file.txt`),
    "written to <path>",
  );
});

test("keeps ISO timestamps redacted", () => {
  assert.equal(
    normalizeOutput("started at 2026-08-03T09:16:29.168-04:00"),
    "started at <time>",
  );
});

test("preserves short hexadecimal prose", () => {
  assert.equal(normalizeOutput("the word face remains"), "the word face remains");
});
