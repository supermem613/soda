// Parity gate for the handrolled in-process unified diff (zero-IO PAL).
//
// soda consumes only the hunk portion of git's diff (clDiff strips everything
// before the first `@@`). So this compares the chunkOnly stream of the
// handrolled diff against real `git diff --no-index` on fixed edge cases plus
// randomized scenarios, asserting byte-identity of what soda actually uses.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { diffNoIndex } from "../../src/platform/memgit/diff.js";

function isolatedEnv(dir: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

/** Everything from the first `@@` line onward -- the part soda emits. */
function chunkOnly(s: string): string {
  const i = s.search(/^@@ /m);
  return i === -1 ? "" : s.slice(i);
}

function assertParity(left: string, right: string): void {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dfp-")));
  try {
    const lp = path.join(dir, "l");
    const rp = path.join(dir, "r");
    fs.writeFileSync(lp, left);
    fs.writeFileSync(rp, right);
    const args = ["diff", "--no-index", "--no-color", "--", lp, rp];
    const real = spawnSync("git", args, { cwd: dir, env: isolatedEnv(dir) });
    const realOut = chunkOnly((real.stdout ?? Buffer.alloc(0)).toString("utf8"));
    const mineOut = chunkOnly(diffNoIndex(args).stdout.toString("utf8"));
    const ctx = `\nleft=${JSON.stringify(left)}\nright=${JSON.stringify(right)}\n--- real ---\n${realOut}\n--- mine ---\n${mineOut}`;
    assert.equal(mineOut, realOut, `hunk bytes differ${ctx}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

const fixed: Array<[string, string]> = [
  ["a\nb\nc\nd\ne\nf\ng\n", "a\nb\nc\nX\ne\nf\ng\n"],
  ["a\nb\nc\nd\ne\nf\ng\n", "a\nb\nc\nd\ne\nf\ng\nh\n"],
  ["x\ny\nz\n", "x\ny\nz"],
  ["x\ny\nz", "x\ny\nz\n"],
  ["a\nb\nc\n", "a\nc\n"],
  ["a\nc\n", "a\nb\nc\n"],
  ["1\n2\n3\n4\n5\n6\n7\n8\n9\n", "1\n2\n3\nX\n5\n6\n7\nY\n9\n"],
  ["", "new\ncontent\n"],
  ["old\ncontent\n", ""],
  ["same\n", "same\n"],
  ["fn foo\n  a\n  b\n  c\n", "fn foo\n  a\n  CHANGED\n  c\n"],
];

describe("handrolled diff matches real git diff --no-index (hunk stream)", () => {
  for (const [i, [l, r]] of fixed.entries()) {
    it(`fixed case ${i}`, () => {
      assertParity(l, r);
    });
  }

  it("randomized diff scenarios match real git", () => {
    let seed = 0x2bad4d2;
    const rand = (): number => {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed / 0x7fffffff;
    };
    const mutate = (lines: string[]): string[] => {
      const out = [...lines];
      const edits = Math.floor(rand() * 4);
      for (let e = 0; e < edits; e += 1) {
        const op = rand();
        const at = Math.floor(rand() * (out.length + 1));
        if (op < 0.4 && out.length > 0) {
          out.splice(Math.min(at, out.length - 1), 1);
        } else if (op < 0.7) {
          out.splice(at, 0, `ins${Math.floor(rand() * 100)}`);
        } else if (out.length > 0) {
          out[Math.min(at, out.length - 1)] = `mod${Math.floor(rand() * 100)}`;
        }
      }
      return out;
    };
    let pass = 0;
    let fail = 0;
    const failures: string[] = [];
    for (let n = 0; n < 300; n += 1) {
      const len = 1 + Math.floor(rand() * 12);
      const baseLines = Array.from({ length: len }, (_, k) => `line${k}`);
      const left = baseLines.map((l) => `${l}\n`).join("");
      const rightLines = mutate(baseLines);
      const right = rightLines.map((l) => `${l}\n`).join("");
      try {
        assertParity(left, right);
        pass += 1;
      } catch (err) {
        fail += 1;
        if (failures.length < 3) {
          failures.push((err as Error).message);
        }
      }
    }
    // Report the empirical parity rate; require full parity to pass.
    assert.equal(fail, 0, `diff parity: ${pass}/${pass + fail} passed; sample failures:\n${failures.join("\n\n")}`);
  });
});
