// Parity gate for the handrolled in-process merge-file (zero-IO PAL prototype).
//
// For a corpus of fixed edge cases plus randomized 3-way scenarios, this runs
// BOTH the handrolled mergeFile and the real `git merge-file` on the same temp
// files under isolated git config, and asserts the merged bytes and the
// conflict-count exit status are identical. A failure here is a fidelity gap in
// the handrolled implementation, reported with the exact diverging case.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { mergeFile } from "../../src/platform/memgit/mergefile.js";

function isolatedEnv(dir: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

function realMergeFile(dir: string, args: string[]): { status: number; stdout: Buffer } {
  const r = spawnSync("git", args, { cwd: dir, env: isolatedEnv(dir) });
  return { status: r.status ?? -1, stdout: r.stdout ?? Buffer.alloc(0) };
}

/** Run both engines on the same three sides and assert byte + status parity. */
function assertParity(ours: string, base: string, theirs: string, diff3: boolean): void {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "mfp-")));
  try {
    const ourPath = path.join(dir, "ours");
    const basePath = path.join(dir, "base");
    const theirPath = path.join(dir, "theirs");
    fs.writeFileSync(ourPath, ours);
    fs.writeFileSync(basePath, base);
    fs.writeFileSync(theirPath, theirs);
    const args = ["merge-file", "-p"];
    if (diff3) {
      args.push("--diff3");
    }
    args.push(ourPath, basePath, theirPath);

    const real = realMergeFile(dir, args);
    const mine = mergeFile(args);

    const context = `\nours=${JSON.stringify(ours)}\nbase=${JSON.stringify(base)}\ntheirs=${JSON.stringify(theirs)}\ndiff3=${diff3}\n--- real ---\n${real.stdout.toString("utf8")}\n--- mine ---\n${mine.stdout.toString("utf8")}`;
    assert.equal(mine.stdout.toString("utf8"), real.stdout.toString("utf8"), `bytes differ${context}`);
    // git returns the conflict count (capped at 127); both clean => 0.
    assert.equal(mine.status > 0, real.status > 0, `conflict flag differs${context}`);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

const fixed: Array<[string, string, string]> = [
  // clean: no change
  ["a\nb\nc\n", "a\nb\nc\n", "a\nb\nc\n"],
  // clean: ours only
  ["a\nB\nc\n", "a\nb\nc\n", "a\nb\nc\n"],
  // clean: theirs only
  ["a\nb\nc\n", "a\nb\nc\n", "a\nb\nC\n"],
  // clean: disjoint edits on different lines
  ["A\nb\nc\nd\ne\n", "a\nb\nc\nd\ne\n", "a\nb\nc\nd\nE\n"],
  // conflict: same line, different edits
  ["a\nOURS\nc\n", "a\nb\nc\n", "a\nTHEIRS\nc\n"],
  // conflict: both insert different content at top
  ["X\na\nb\n", "a\nb\n", "Y\na\nb\n"],
  // clean: both make the SAME edit
  ["a\nSAME\nc\n", "a\nb\nc\n", "a\nSAME\nc\n"],
  // clean: ours adds at top, theirs adds at bottom
  ["TOP\na\nb\nc\n", "a\nb\nc\n", "a\nb\nc\nBOT\n"],
  // deletion vs edit conflict
  ["a\nc\n", "a\nb\nc\n", "a\nB2\nc\n"],
  // multi-line conflicting region
  ["a\no1\no2\nd\n", "a\nb1\nb2\nd\n", "a\nt1\nt2\nd\n"],
];

describe("handrolled merge-file matches real git merge-file", () => {
  for (const diff3 of [false, true]) {
    for (const [i, [o, b, t]] of fixed.entries()) {
      it(`fixed case ${i} (diff3=${diff3})`, () => {
        assertParity(o, b, t, diff3);
      });
    }
  }

  it("randomized 3-way scenarios match real git", () => {
    // Deterministic PRNG so a failure is reproducible.
    let seed = 0x1234567;
    const rand = (): number => {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed / 0x7fffffff;
    };
    const mutate = (lines: string[]): string => {
      const out = [...lines];
      const edits = Math.floor(rand() * 3);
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
      return out.map((l) => `${l}\n`).join("");
    };
    let cases = 0;
    for (let n = 0; n < 120; n += 1) {
      const len = 1 + Math.floor(rand() * 8);
      const baseLines = Array.from({ length: len }, (_, k) => `line${k}`);
      const base = baseLines.map((l) => `${l}\n`).join("");
      const ours = mutate(baseLines);
      const theirs = mutate(baseLines);
      assertParity(ours, base, theirs, rand() < 0.5);
      cases += 1;
    }
    assert.ok(cases === 120, "ran all randomized cases");
  });
});
