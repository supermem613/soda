import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { threeWayMergeBlob } from "../../src/merge/threeWayMerge.js";

// git merge-file does not need a repo; cwd just sets where git runs. The test
// process runs from the soda repo root, which is a valid cwd.
const repoRoot = process.cwd();

describe("threeWayMergeBlob — dynamic marker length", () => {
  it("emits markers longer than any marker-like run already in the content", () => {
    // Both sides carry a literal 7-character `=======` content line and conflict
    // elsewhere. With fixed 7-char markers the conflict separator would be
    // indistinguishable from that content line, so the markers must grow to 8.
    const base = Buffer.from("L1\nMID\nL3\n");
    const ours = Buffer.from("OURS\nMID\n=======\nOX\n");
    const theirs = Buffer.from("THEIRS\nMID\n=======\nTX\n");

    const merged = threeWayMergeBlob(repoRoot, ours, base, theirs);
    assert.equal(merged.clean, false, "the sides genuinely conflict");

    const lines = merged.bytes.toString("utf8").split("\n");
    // The opening / closing markers grew to exactly 8 (one past the 7-run content).
    assert.ok(
      lines.some((l) => /^<{8}(?!<)/.test(l)),
      "the opening conflict marker is at least 8 '<' characters",
    );
    assert.ok(
      lines.some((l) => /^>{8}(?!>)/.test(l)),
      "the closing conflict marker is at least 8 '>' characters",
    );
    // The literal 7-'=' content line survives verbatim, never consumed as the
    // (now 8-'=') conflict separator.
    assert.ok(lines.includes("======="), "the 7-'=' content line is preserved as content");
  });

  it("uses the default 7-character markers when the content has no marker-like runs", () => {
    const base = Buffer.from("a\nb\nc\n");
    const ours = Buffer.from("A\nb\nc\n");
    const theirs = Buffer.from("Z\nb\nc\n");

    const merged = threeWayMergeBlob(repoRoot, ours, base, theirs);
    assert.equal(merged.clean, false);

    const lines = merged.bytes.toString("utf8").split("\n");
    assert.ok(
      lines.some((l) => /^<{7}(?!<)/.test(l)),
      "ordinary content keeps the standard 7-character marker",
    );
  });
});

describe("threeWayMergeBlob — diff3 style + marker size", () => {
  const base = Buffer.from("top\nORIG\nbot\n");
  const ours = Buffer.from("top\nAAA\nbot\n");
  const theirs = Buffer.from("top\nBBB\nbot\n");

  it("emits the base block under --diff3 and reports the marker size", () => {
    const r = threeWayMergeBlob(repoRoot, ours, base, theirs, { diff3: true });
    assert.equal(r.clean, false);
    assert.equal(r.markerSize, 7, "ordinary content uses the default 7-character markers");
    const text = r.bytes.toString("utf8");
    assert.match(text, /^\|{7} /m, "diff3 output carries the ||||||| base block");
    assert.match(text, /^ORIG$/m, "the base side appears between ||||||| and =======");
  });

  it("keeps the 2-way default free of the base block and reports its marker size", () => {
    const def = threeWayMergeBlob(repoRoot, ours, base, theirs);
    assert.equal(def.clean, false);
    assert.equal(def.markerSize, 7, "the default reports its marker size");
    const text = def.bytes.toString("utf8");
    assert.doesNotMatch(text, /^\|{7}/m, "the 2-way default has no base block");
    assert.match(text, /^<{7} /m, "the 2-way default still carries the ours fence");
    assert.match(text, /^>{7} /m, "the 2-way default still carries the theirs fence");
  });
});
