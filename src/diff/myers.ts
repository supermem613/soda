/**
 * Minimal edit script over two token arrays, in linear space.
 *
 * This is Myers' O(ND) algorithm with the divide-and-conquer refinement, so
 * memory is O(N + M) regardless of how different the two sides are. Both of
 * soda's diff consumers previously held a quadratic structure: the chunk
 * aligner materialized a full LCS table, and the git-compatible hunk formatter
 * kept one frontier snapshot per edit-distance step. Either one exhausted a 4 GB
 * heap on ordinary files, so the linear-space form is the shared engine now.
 *
 * Tokens are compared with `===`, so callers hand in strings chosen to make
 * string equality mean byte equality. The script is minimal for any region
 * whose two sides differ by at most 2 * MAX_EDIT_DISTANCE edits, which covers
 * every ordinary change; beyond that it stays fine-grained and correct but is
 * no longer guaranteed to be the shortest one. `diffTokensExact` removes that
 * search bound without changing the linear-space traversal.
 */

/** One step of the script: keep a token, drop one from `a`, or add one from `b`. */
export type EditOp = "=" | "-" | "+";

/**
 * Work item for the explicit traversal stack.
 *
 * The stack replaces recursion so that a deeply divided diff cannot overflow
 * the JavaScript call stack on a large file. Items are popped from the end, so
 * a split pushes its three pieces in reverse to keep the script in order.
 */
type Item =
  | { kind: "split"; aLo: number; aHi: number; bLo: number; bHi: number }
  | { kind: "run"; op: EditOp; count: number };

interface Snake {
  aStart: number;
  bStart: number;
  aEnd: number;
  bEnd: number;
}

/**
 * Largest edit distance explored before a region is split on a best guess
 * rather than on the true middle of the edit path.
 *
 * Myers is O(ND), so cost grows with how DIFFERENT the two sides are, not with
 * how big they are. Two entirely disjoint 40,000-line files took 44 s to align
 * exactly. git bounds the same search for the same reason.
 *
 * Hitting the bound does NOT abandon the region. The search splits at the
 * furthest point its frontier reached and keeps going on both halves, so the
 * alignment stays fine-grained and only its optimality suffers. That matters
 * because chunk ownership anchors on the resulting segments: collapsing an
 * over-budget region into one wholesale replacement would merge chunks that
 * different changelists own.
 *
 * The bound is a flat count, not a fraction of the input, so an ordinary change
 * is always aligned exactly however large the file is. A region is exact while
 * the two sides differ by at most twice this, because the middle of an edit
 * path of D edits is found at d = ceil(D / 2).
 */
const MAX_EDIT_DISTANCE = 4096;

/**
 * Locate the middle snake of the edit path between the two ranges.
 *
 * Forward and backward frontiers advance one edit-distance step at a time until
 * they overlap; the diagonal run at the overlap splits the problem in two. The
 * two frontier arrays are reused across calls, so the caller owns them and this
 * clears only the band it is about to touch.
 *
 * In bounded mode, when the frontiers have not met by MAX_EDIT_DISTANCE steps this returns the
 * furthest point the forward frontier reached, as an empty snake. That is still
 * a point on a real edit path, so both halves remain well formed; it is only no
 * longer guaranteed to lie on a SHORTEST one.
 *
 * The ranges must be non-empty and must share neither a first nor a last token,
 * which is what guarantees the returned snake splits into strictly smaller
 * subproblems and the traversal terminates.
 */
function middleSnake(
  a: readonly string[],
  b: readonly string[],
  aLo: number,
  aHi: number,
  bLo: number,
  bHi: number,
  vf: Int32Array,
  vb: Int32Array,
  offset: number,
  exact: boolean,
): Snake {
  const n = aHi - aLo;
  const m = bHi - bLo;
  const delta = n - m;
  const odd = (delta & 1) !== 0;
  const fullDistance = Math.ceil((n + m) / 2);
  const dMax = exact ? fullDistance : Math.min(fullDistance, MAX_EDIT_DISTANCE);

  // The furthest the forward frontier has reached, used only if the bound is
  // hit. The endpoints are excluded so the split always makes progress: the
  // origin would recurse on the same range, and the far corner would leave the
  // other half empty after having consumed nothing.
  let bestA = -1;
  let bestB = -1;
  let bestReach = -1;

  // Only the diagonals this call can reach are cleared, which keeps the reset
  // proportional to the work rather than to the whole array. Every read and
  // write below stays within one step of the frontier, so the band is dMax + 1
  // wide on each side of the origin.
  const lo = offset - dMax - 1;
  const hi = offset + dMax + 1;
  vf.fill(0, lo, hi + 1);
  vb.fill(0, lo, hi + 1);

  for (let d = 0; d <= dMax; d += 1) {
    for (let k = -d; k <= d; k += 2) {
      let x: number;
      if (k === -d || (k !== d && vf[offset + k - 1] < vf[offset + k + 1])) {
        x = vf[offset + k + 1];
      } else {
        x = vf[offset + k - 1] + 1;
      }
      let y = x - k;
      const snakeA = x;
      const snakeB = y;
      while (x < n && y < m && a[aLo + x] === b[bLo + y]) {
        x += 1;
        y += 1;
      }
      vf[offset + k] = x;
      if (x <= n && y >= 0 && y <= m && x + y > bestReach && (x > 0 || y > 0) && (x < n || y < m)) {
        bestReach = x + y;
        bestA = x;
        bestB = y;
      }
      const back = delta - k;
      if (odd && back >= -(d - 1) && back <= d - 1 && x + vb[offset + back] >= n) {
        return { aStart: aLo + snakeA, bStart: bLo + snakeB, aEnd: aLo + x, bEnd: bLo + y };
      }
    }
    for (let k = -d; k <= d; k += 2) {
      let x: number;
      if (k === -d || (k !== d && vb[offset + k - 1] < vb[offset + k + 1])) {
        x = vb[offset + k + 1];
      } else {
        x = vb[offset + k - 1] + 1;
      }
      let y = x - k;
      const snakeA = x;
      const snakeB = y;
      while (x < n && y < m && a[aHi - 1 - x] === b[bHi - 1 - y]) {
        x += 1;
        y += 1;
      }
      vb[offset + k] = x;
      const forward = delta - k;
      if (!odd && forward >= -d && forward <= d && x + vf[offset + forward] >= n) {
        return {
          aStart: aLo + n - x,
          bStart: bLo + m - y,
          aEnd: aLo + n - snakeA,
          bEnd: bLo + m - snakeB,
        };
      }
    }
  }
  if (exact) {
    throw new Error("Exact Myers search did not find a middle snake.");
  }
  // The bound was reached. Split at the furthest point on the forward frontier,
  // as an empty snake, so both halves are still aligned in detail. The first
  // step of any search records a point that is neither endpoint, so the
  // fallback below is unreachable and exists only to keep the split defined.
  const splitA = bestReach >= 0 ? bestA : Math.min(1, n);
  const splitB = bestReach >= 0 ? bestB : 0;
  return { aStart: aLo + splitA, bStart: bLo + splitB, aEnd: aLo + splitA, bEnd: bLo + splitB };
}

/**
 * Compute a minimal edit script over two token arrays.
 *
 * The result has one entry per token of the alignment, in order: `=` consumes
 * one token from each side, `-` one from `a`, `+` one from `b`. Its length is
 * therefore bounded by `a.length + b.length`. The script is minimal except
 * inside regions whose sides differ by more than 2 * MAX_EDIT_DISTANCE edits,
 * unless exact search was requested.
 */
function diffMinimal(a: readonly string[], b: readonly string[], exact: boolean): EditOp[] {
  const ops: EditOp[] = [];
  if (a.length === 0 && b.length === 0) {
    return ops;
  }

  // Diagonals run from -(n+m) to n+m, and the overlap test reads the mirrored
  // diagonal `delta - k`, so the band is sized for both.
  const span = a.length + b.length;
  const offset = span + 1;
  const vf = new Int32Array(2 * span + 3);
  const vb = new Int32Array(2 * span + 3);

  const stack: Item[] = [{ kind: "split", aLo: 0, aHi: a.length, bLo: 0, bHi: b.length }];
  while (stack.length > 0) {
    const item = /* SAFETY: asserted as Item. */ stack.pop() as Item;
    if (item.kind === "run") {
      for (let i = 0; i < item.count; i += 1) {
        ops.push(item.op);
      }
      continue;
    }

    let { aLo, aHi, bLo, bHi } = item;
    let prefix = 0;
    while (aLo < aHi && bLo < bHi && a[aLo] === b[bLo]) {
      prefix += 1;
      aLo += 1;
      bLo += 1;
    }
    let suffix = 0;
    while (aHi > aLo && bHi > bLo && a[aHi - 1] === b[bHi - 1]) {
      suffix += 1;
      aHi -= 1;
      bHi -= 1;
    }
    for (let i = 0; i < prefix; i += 1) {
      ops.push("=");
    }

    // Pushed in reverse so the middle is emitted before the trailing run.
    if (suffix > 0) {
      stack.push({ kind: "run", op: "=", count: suffix });
    }
    if (aLo === aHi) {
      if (bHi > bLo) {
        stack.push({ kind: "run", op: "+", count: bHi - bLo });
      }
      continue;
    }
    if (bLo === bHi) {
      stack.push({ kind: "run", op: "-", count: aHi - aLo });
      continue;
    }

    const snake = middleSnake(a, b, aLo, aHi, bLo, bHi, vf, vb, offset, exact);
    stack.push({ kind: "split", aLo: snake.aEnd, aHi, bLo: snake.bEnd, bHi });
    if (snake.aEnd > snake.aStart) {
      stack.push({ kind: "run", op: "=", count: snake.aEnd - snake.aStart });
    }
    stack.push({ kind: "split", aLo, aHi: snake.aStart, bLo, bHi: snake.bStart });
  }
  return ops;
}

export function diffTokens(a: readonly string[], b: readonly string[]): EditOp[] {
  return diffTokensWithMode(a, b, false);
}

/** One exact minimum script is not proof of continuity between existing owners. */
export function diffTokensExact(a: readonly string[], b: readonly string[]): EditOp[] {
  return diffTokensWithMode(a, b, true);
}

/**
 * Compute the edit script that turns `a` into `b`.
 *
 * A token that occurs on only one side cannot appear in any common subsequence,
 * so removing it before the search and splicing it back afterwards leaves the
 * longest common subsequence, and therefore the length of the script, exactly
 * as it was. What it does change is cost: Myers is O(ND), so it is priced by
 * how many edits separate the two sides, and one-sided tokens are pure edits.
 * A file regenerated with a change on every other line has an edit distance of
 * roughly N before the reduction and near zero after it, which is the
 * difference between quadratic and linear on the shapes that actually hurt.
 * git reduces its own input the same way.
 *
 * Trimming the common prefix and suffix first keeps the ordinary case, a small
 * edit in a large file, from hashing the whole file to learn nothing.
 */
function diffTokensWithMode(a: readonly string[], b: readonly string[], exact: boolean): EditOp[] {
  const ops: EditOp[] = [];
  const aLen = a.length;
  const bLen = b.length;

  let head = 0;
  while (head < aLen && head < bLen && a[head] === b[head]) {
    head += 1;
  }
  let tail = 0;
  while (tail < aLen - head && tail < bLen - head && a[aLen - 1 - tail] === b[bLen - 1 - tail]) {
    tail += 1;
  }
  for (let i = 0; i < head; i += 1) {
    ops.push("=");
  }

  const aMid = a.slice(head, aLen - tail);
  const bMid = b.slice(head, bLen - tail);
  const inA = new Set(aMid);
  const inB = new Set(bMid);

  const aKeep: string[] = [];
  for (const token of aMid) {
    if (inB.has(token)) {
      aKeep.push(token);
    }
  }
  const bKeep: string[] = [];
  for (const token of bMid) {
    if (inA.has(token)) {
      bKeep.push(token);
    }
  }

  // Replay the reduced script over the full middle, emitting each removed token
  // as the edit it was always going to be just before the op that follows it.
  let i = 0;
  let j = 0;
  for (const op of diffMinimal(aKeep, bKeep, exact)) {
    if (op !== "+") {
      while (i < aMid.length && !inB.has(aMid[i])) {
        ops.push("-");
        i += 1;
      }
    }
    if (op !== "-") {
      while (j < bMid.length && !inA.has(bMid[j])) {
        ops.push("+");
        j += 1;
      }
    }
    ops.push(op);
    if (op !== "+") {
      i += 1;
    }
    if (op !== "-") {
      j += 1;
    }
  }
  while (i < aMid.length) {
    ops.push("-");
    i += 1;
  }
  while (j < bMid.length) {
    ops.push("+");
    j += 1;
  }

  for (let k = 0; k < tail; k += 1) {
    ops.push("=");
  }
  return ops;
}

/** Ownership correspondence cannot use the presentation diff's bounded search. */
export function minimumEditDistance(a: readonly string[], b: readonly string[]): number {
  let head = 0;
  while (head < a.length && head < b.length && a[head] === b[head]) {
    head += 1;
  }
  let tail = 0;
  while (tail < a.length - head && tail < b.length - head &&
    a[a.length - tail - 1] === b[b.length - tail - 1]) {
    tail += 1;
  }
  // These reductions affect distance only. The ownership graph must retain the original token sequences.
  const aMid = a.slice(head, a.length - tail);
  const bMid = b.slice(head, b.length - tail);
  const inA = new Set(aMid);
  const inB = new Set(bMid);
  const left = aMid.filter((token) => inB.has(token));
  const right = bMid.filter((token) => inA.has(token));
  const forced = aMid.length + bMid.length - left.length - right.length;
  const span = left.length + right.length;
  if (left.length === 0 || right.length === 0) {
    return forced + span;
  }
  const offset = span + 1;
  const frontier = new Float64Array(2 * span + 3);
  for (let distance = 0; distance <= span; distance += 1) {
    for (let diagonal = -distance; diagonal <= distance; diagonal += 2) {
      let x = diagonal === -distance ||
        (diagonal !== distance && frontier[offset + diagonal - 1] < frontier[offset + diagonal + 1])
        ? frontier[offset + diagonal + 1]
        : frontier[offset + diagonal - 1] + 1;
      let y = x - diagonal;
      while (x < left.length && y < right.length && left[x] === right[y]) {
        x += 1;
        y += 1;
      }
      if (x >= left.length && y >= right.length) {
        return forced + distance;
      }
      frontier[offset + diagonal] = x;
    }
  }
  throw new Error("Exact edit distance exhausted its finite search space.");
}
