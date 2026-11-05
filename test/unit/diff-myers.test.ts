import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { diffTokens, diffTokensExact, minimumEditDistance, type EditOp } from "../../src/diff/myers.js";

type ApplyResultContract = { out: string[]; keeps: number };
function apply(a: string[], b: string[], ops: EditOp[]): ApplyResultContract {
  const out: string[] = [];
  let i = 0;
  let j = 0;
  let keeps = 0;
  for (const op of ops) {
    if (op === "=") {
      assert.equal(a[i], b[j], "a keep must line up on both sides");
      out.push(b[j]);
      i += 1;
      j += 1;
      keeps += 1;
    } else if (op === "-") {
      i += 1;
    } else {
      out.push(b[j]);
      j += 1;
    }
  }
  assert.equal(i, a.length, "the script must consume all of a");
  assert.equal(j, b.length, "the script must consume all of b");
  return { out, keeps };
}

function lcsLength(a: string[], b: string[]): number {
  const dp: number[][] = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      dp[i][j] = a[i] === b[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  return dp[0][0];
}

function tokens(s: string): string[] {
  return s === "" ? [] : s.split(" ");
}

describe("diff/myers exact distance", () => {
  it("agrees with an independent LCS oracle for every short repeated-alphabet pair", () => {
    const inputs: string[][] = [[]];
    for (let length = 1; length <= 4; length += 1) {
      for (const prefix of inputs.filter((input) => input.length === length - 1)) {
        inputs.push([...prefix, "a"], [...prefix, "b"]);
      }
    }
    for (const a of inputs) {
      for (const b of inputs) {
        assert.equal(minimumEditDistance(a, b), a.length + b.length - 2 * lcsLength(a, b), JSON.stringify([a, b]));
        const { out, keeps } = apply(a, b, diffTokensExact(a, b));
        assert.deepEqual(out, b, JSON.stringify([a, b]));
        assert.equal(keeps, lcsLength(a, b), JSON.stringify([a, b]));
      }
    }
  });

  it("keeps the minimum beyond the presentation diff search bound", () => {
    const block = Array<string>(5_000).fill("a");
    const other = Array<string>(block.length).fill("b");
    assert.equal(minimumEditDistance([...block, ...other], [...other, ...block]), 2 * block.length);
  });
});

describe("diff/myers edit script", () => {
  const pairs: Array<[string, string]> = [
    ["", ""],
    ["a", ""],
    ["", "a"],
    ["a b c", "a b c"],
    ["a b c", "a B c"],
    ["a b c", "a c"],
    ["a c", "a b c"],
    ["a b", "x y"],
    ["a a b b a", "b c c"],
    ["c c c a", "b a b c c"],
    ["b c b c c", "c"],
  ];
  for (const [left, right] of pairs) {
    it(`turns ${JSON.stringify(left)} into ${JSON.stringify(right)} minimally`, () => {
      const a = tokens(left);
      const b = tokens(right);
      const { out, keeps } = apply(a, b, diffTokens(a, b));
      assert.deepEqual(out, b, "applying the script must produce b");
      assert.equal(keeps, lcsLength(a, b), "the script must keep a longest common subsequence");
    });
  }

  it("is minimal on randomized inputs over a repetitive alphabet", () => {
    // A small alphabet is what makes ties between equally short scripts common,
    // so this is the shape that catches an off-by-one in the frontier search.
    const alphabet = ["a", "b", "c"];
    for (let trial = 0; trial < 2000; trial += 1) {
      const a = Array.from({ length: Math.floor(Math.random() * 9) }, () => alphabet[Math.floor(Math.random() * 3)]);
      const b = Array.from({ length: Math.floor(Math.random() * 9) }, () => alphabet[Math.floor(Math.random() * 3)]);
      const { out, keeps } = apply(a, b, diffTokens(a, b));
      assert.deepEqual(out, b, `applying the script must produce b for ${JSON.stringify([a, b])}`);
      assert.equal(keeps, lcsLength(a, b), `script must be minimal for ${JSON.stringify([a, b])}`);
    }
  });

  it("aligns one edit inside a large input in linear memory", () => {
    // The quadratic predecessor allocated a table of a.length x b.length here,
    // which is 6.4 GB at this size and killed the process. Growth is what is
    // under test, so the assertion is on heap delta rather than on wall time.
    const a = Array.from({ length: 200_000 }, (_, i) => `line ${i}`);
    const b = a.slice();
    b[100_000] = "CHANGED";
    const before = process.memoryUsage().heapUsed;
    const ops = diffTokens(a, b);
    const grew = process.memoryUsage().heapUsed - before;
    assert.equal(
      ops.filter((op) => op !== "=").length,
      2,
      "one replaced line is one delete plus one insert",
    );
    assert.ok(grew < 200_000_000, `alignment should stay well under 200 MB, grew ${grew} bytes`);
  });

  it("keeps a partly-similar input fine-grained past the search bound", () => {
    // Over the bound the search stops finding the true middle of the edit path,
    // but it must still align the parts that DO match. Collapsing the region
    // into one replacement would merge chunks that separate changelists own, so
    // this pins the surviving structure rather than just the round trip.
    // Every third line is shared, and the 20,000 edits exceed the bound.
    const a: string[] = [];
    const b: string[] = [];
    for (let i = 0; i < 15_000; i += 1) {
      a.push(`shared ${i}`, `left only ${i}`);
      b.push(`shared ${i}`, `right only ${i}`);
    }
    const ops = diffTokens(a, b);
    const { out, keeps } = apply(a, b, ops);
    assert.deepEqual(out, b, "applying the script must produce b");
    assert.ok(keeps > 14_000, `the shared lines must still be matched, kept only ${keeps}`);

    // Matched lines must be spread across the whole file, not just its ends.
    let runs = 0;
    for (let i = 0; i < ops.length; i += 1) {
      if (ops[i] === "=" && (i === 0 || ops[i - 1] !== "=")) {
        runs += 1;
      }
    }
    assert.ok(runs > 14_000, `expected many separate matched runs, found ${runs}`);
  });

  it("stays minimal when most tokens exist on only one side", () => {
    // Tokens absent from the other side are dropped before the search and
    // spliced back after, so a wide alphabet is what exercises that path. The
    // narrow-alphabet case above drops nothing.
    let seed = 987_654_321;
    const rnd = (n: number): number => {
      seed = (seed * 1_103_515_245 + 12_345) & 0x7fffffff;
      return seed % n;
    };
    for (const alphabet of [8, 40, 400]) {
      for (let trial = 0; trial < 300; trial += 1) {
        const a = Array.from({ length: rnd(30) }, () => `t${rnd(alphabet)}`);
        const b = Array.from({ length: rnd(30) }, () => `t${rnd(alphabet)}`);
        const { out, keeps } = apply(a, b, diffTokens(a, b));
        assert.deepEqual(out, b);
        assert.equal(keeps, lcsLength(a, b), `not minimal for ${JSON.stringify({ a, b })}`);
      }
    }
  });

});
