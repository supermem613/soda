// Differential parity: real git `diff --no-index` vs soda in-process diff.
// Bulk alignment/golden coverage lives in test/unit/diff-parity.test.ts (zero IO).
// This file keeps three live anti-drift canaries only — one spawn each. No matrix.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";

import { diffNoIndex } from "../../../src/git/diff.js";
import { makeEnv, mkTempDir, runGit } from "./real-interop.js";

/** Everything from the first `@@` on, which is the part soda emits. */
function chunkOnly(text: string): string {
  const at = text.search(/^@@ /m);
  return at === -1 ? "" : text.slice(at);
}

const HEADING_80 = `f${"x".repeat(120)}`;
const INDENTED = Array.from({ length: 12 }, (_, i) => `  pad${i}`);

function withHeading(heading: string, last: string, eol: string): string {
  return [heading, ...INDENTED, last].map((line) => line + eol).join("");
}

describe("in-process diff matches real git for the behaviors soda relies on", () => {
  // Three canaries: git's 80-char heading cap, binary binary-diff, and directory
  // form used by clDiff. Unit goldens own the remaining flat/directory classes.
  it("matches git on heading-cap, binary, and directory canaries", async () => {
    const dir = mkTempDir("soda-diff-parity-");
    const home = mkTempDir("soda-diff-parity-home-");
    try {
      const leftPath = path.join(dir, "l");
      const rightPath = path.join(dir, "r");
      const env = makeEnv(home);

      // 1) Heading longer than git's 80 character cap (chunk-only).
      fs.writeFileSync(leftPath, withHeading(HEADING_80, "  old", "\n"));
      fs.writeFileSync(rightPath, withHeading(HEADING_80, "  new", "\n"));
      {
        const real = await runGit(
          ["diff", "--no-index", "--no-color", "--", leftPath, rightPath],
          dir,
          env,
        );
        const inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftPath, rightPath]);
        assert.equal(
          chunkOnly(inProcess.stdout.toString("utf8")),
          chunkOnly(real.stdout),
          "hunk stream must match real git: heading longer than git's 80 character cap",
        );
        assert.equal(inProcess.status, real.status, "exit status must match real git: heading cap");
      }

      // 2) Binary content differs (chunk-only).
      fs.writeFileSync(leftPath, Buffer.from([0, 1, 2, 3, 0, 255]));
      fs.writeFileSync(rightPath, Buffer.from([0, 9, 2, 3, 0, 254]));
      {
        const real = await runGit(
          ["diff", "--no-index", "--no-color", "--", leftPath, rightPath],
          dir,
          env,
        );
        const inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftPath, rightPath]);
        assert.equal(
          chunkOnly(inProcess.stdout.toString("utf8")),
          chunkOnly(real.stdout),
          "hunk stream must match real git: binary content differs",
        );
        assert.equal(inProcess.status, real.status, "exit status must match real git: binary");
      }

      // 3) Directory form (full output including headers) — clDiff batch path.
      const leftRoot = path.join(dir, "base");
      const rightRoot = path.join(dir, "target");
      fs.mkdirSync(path.join(leftRoot, "0", "src"), { recursive: true });
      fs.mkdirSync(path.join(leftRoot, "1", "deep", "nested"), { recursive: true });
      fs.mkdirSync(path.join(leftRoot, "1", "a"), { recursive: true });
      fs.mkdirSync(path.join(rightRoot, "0", "src"), { recursive: true });
      fs.mkdirSync(path.join(rightRoot, "1", "deep", "nested"), { recursive: true });
      fs.mkdirSync(path.join(rightRoot, "1", "a"), { recursive: true });
      fs.writeFileSync(path.join(leftRoot, "0", "src", "a.txt"), "one\ntwo\n");
      fs.writeFileSync(path.join(leftRoot, "1", "deep", "nested", "b.txt"), "alpha\n");
      fs.writeFileSync(path.join(leftRoot, "0", "util.ts"), "root original\n");
      fs.writeFileSync(path.join(leftRoot, "1", "a", "util.ts"), "a original\n");
      fs.writeFileSync(path.join(rightRoot, "0", "src", "a.txt"), "one\nTWO\n");
      fs.writeFileSync(path.join(rightRoot, "1", "deep", "nested", "b.txt"), "alpha\nbeta\n");
      fs.writeFileSync(path.join(rightRoot, "0", "util.ts"), "root edited\n");
      fs.writeFileSync(path.join(rightRoot, "1", "a", "util.ts"), "a edited\n");
      {
        const real = await runGit(
          ["diff", "--no-index", "--no-color", "--", leftRoot, rightRoot],
          dir,
          env,
        );
        const inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftRoot, rightRoot]);
        assert.equal(
          inProcess.stdout.toString("utf8"),
          real.stdout,
          "directory diff must match real git in full: nested paths and repeated basenames",
        );
        assert.equal(inProcess.status, real.status, "exit status must match real git: directory");
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
