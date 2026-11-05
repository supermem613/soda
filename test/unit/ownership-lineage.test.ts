import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { createHash } from "node:crypto";
import { createOwnershipCheckpoint, type OwnershipRegion, type TextOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { LINE_EDGE, correspondenceIslands, lineCorrespondence, resolveWorkOwnership, transportBaseOwnership, type LineCorrespondence } from "../../src/chunks/lineage.js";

type Pair = [number, number];

function checkpoint(base: string, work: string, regions: OwnershipRegion[]): TextOwnershipCheckpoint {
  const parsed = createOwnershipCheckpoint({
    kind: "text",
    baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
    base: Buffer.from(base).toString("base64"),
    work: Buffer.from(work).toString("base64"),
    regions,
  });
  if (parsed.kind !== "text") {
    throw new Error("fixture must be a text checkpoint");
  }
  return parsed;
}

function edit(id: string, cl: string, baseStart: number, baseLines = 1, workStart = baseStart, workLines = baseLines): OwnershipRegion {
  return { id, kind: "edit", cl, baseStart, baseLines, workStart, workLines };
}

function keep(index: number, length = 1, workStart = index): OwnershipRegion {
  return { id: `keep-${index}`, kind: "keep", baseStart: index, baseLines: length, workStart, workLines: length };
}

function owners(regions: OwnershipRegion[]): string[][] {
  return regions.flatMap((region) => region.kind === "keep" ? [] :
    [region.kind === "edit" ? [region.cl] : [...new Set(region.claims.map((claim) => claim.cl))].sort()]);
}
interface OracleCorrespondence {
  distance: number;
  edges: string[];
  islands: string[];
}

function admissibleMatchings(before: string[], after: string[]): Pair[][] {
  let longest = 0;
  let matchings: Pair[][] = [];
  const visit = (oldStart: number, newStart: number, pairs: Pair[]): void => {
    if (pairs.length > longest) {
      longest = pairs.length;
      matchings = [];
    }
    if (pairs.length === longest) {
      matchings.push(pairs);
    }
    for (let i = oldStart; i < before.length; i += 1) {
      for (let j = newStart; j < after.length; j += 1) {
        if (before[i] === after[j]) {
          visit(i + 1, j + 1, [...pairs, [i, j]]);
        }
      }
    }
  };
  visit(0, 0, []);
  return matchings;
}

function exhaustiveCorrespondence(before: string[], after: string[]): OracleCorrespondence {
  const matchings = admissibleMatchings(before, after);
  const edges = new Set<string>();
  const islands = new Set<string>();
  for (const matching of matchings) {
    let oldStart = 0;
    let newStart = 0;
    for (const [oldEnd, newEnd] of [...matching, [before.length, after.length]]) {
      if (oldStart !== oldEnd || newStart !== newEnd) {
        islands.add(`${oldStart},${oldEnd}/${newStart},${newEnd}`);
      }
      for (let i = oldStart; i <= oldEnd; i += 1) {
        for (let j = newStart; j <= newEnd; j += 1) {
          if (i < oldEnd) {
            edges.add(`${i},${j}-${i + 1},${j}`);
          }
          if (j < newEnd) {
            edges.add(`${i},${j}+${i},${j + 1}`);
          }
        }
      }
      if (oldEnd < before.length && newEnd < after.length) {
        edges.add(`${oldEnd},${newEnd}=${oldEnd + 1},${newEnd + 1}`);
      }
      oldStart = oldEnd + 1;
      newStart = newEnd + 1;
    }
  }
  edges.add(`${before.length},${after.length}!`);
  return { distance: before.length + after.length - 2 * matchings[0].length, edges: [...edges].sort(), islands: [...islands].sort() };
}

type OracleBasePlacement = { status: "mapped"; start: number } | { status: "overlap" | "ambiguous" };

function oracleBasePlacement(before: string[], after: string[], start: number, count: number): OracleBasePlacement {
  const starts = new Set<number>();
  let overlap = false;
  for (const matching of admissibleMatchings(before, after)) {
    if (count > 0) {
      const positions = matching.filter(([old]) => old >= start && old < start + count);
      if (positions.length !== count || positions.some(([, next], index) => next !== positions[0][1] + index)) {
        overlap = true;
      } else {
        starts.add(positions[0][1]);
      }
    } else {
      let oldStart = 0;
      let newStart = 0;
      for (const [oldEnd, newEnd] of [...matching, [before.length, after.length]]) {
        if (start >= oldStart && start <= oldEnd) {
          if (newEnd > newStart && (oldStart === oldEnd || (start > oldStart && start < oldEnd))) {
            overlap = true;
          } else {
            starts.add(start === oldEnd ? newEnd : newStart);
          }
          break;
        }
        oldStart = oldEnd + 1;
        newStart = newEnd + 1;
      }
    }
  }
  if (overlap) {
    return { status: "overlap" };
  }
  if (starts.size !== 1) {
    return { status: "ambiguous" };
  }
  return { status: "mapped", start: [...starts][0] };
}

interface OwnershipImage {
  base: string[];
  work: string[];
  deletions: Array<[string, number, number, number]>;
}

type OracleWorkResult = { status: "resolved"; image: OwnershipImage } | { status: "unresolved" };

function oracleAssignedWork(before: string[], after: string[], owners: string[]): OracleWorkResult {
  const groups: Array<{ start: number; end: number; owner: string }> = [];
  for (let i = 0; i < owners.length; i += 1) {
    const last = groups.at(-1);
    if (last?.owner === owners[i]) {
      last.end = i + 1;
    } else {
      groups.push({ start: i, end: i + 1, owner: owners[i] });
    }
  }
  const candidates = new Map<string, OwnershipImage>();
  for (const matching of admissibleMatchings(before, after)) {
    const work: string[] = new Array(after.length);
    const used = new Set<number>();
    for (const [old, next] of matching) {
      work[next] = owners[old];
      used.add(groups.findIndex((group) => old >= group.start && old < group.end));
    }
    let oldStart = 0;
    let newStart = 0;
    const gaps: Array<[number, number, number, number]> = [];
    for (const [oldEnd, newEnd] of [...matching, [before.length, after.length]]) {
      gaps.push([oldStart, oldEnd, newStart, newEnd]);
      if (newEnd > newStart) {
        const consumed = new Set(owners.slice(oldStart, oldEnd));
        if (consumed.size > 1) {
          return { status: "unresolved" };
        }
        const inside = oldStart > 0 && oldStart < owners.length && owners[oldStart - 1] === owners[oldStart];
        const owner = consumed.size === 1 ? [...consumed][0] : inside ? owners[oldStart] : "default";
        work.fill(owner, newStart, newEnd);
        for (let index = 0; index < groups.length; index += 1) {
          if (groups[index].start < oldEnd && groups[index].end > oldStart) {
            used.add(index);
          }
        }
      }
      oldStart = oldEnd + 1;
      newStart = newEnd + 1;
    }
    const deletions: OwnershipImage["deletions"] = [];
    for (let index = 0; index < groups.length; index += 1) {
      if (!used.has(index)) {
        const group = groups[index];
        const gap = gaps.find(([start, end]) => start <= group.start && end >= group.end);
        if (!gap || gap[2] !== gap[3]) {
          throw new Error("reference matching must locate a pure deletion");
        }
        deletions.push([group.owner, group.start, group.end - group.start, gap[2]]);
      }
    }
    const image = { base: owners, work, deletions };
    candidates.set(JSON.stringify(image), image);
  }
  return candidates.size === 1 ? { status: "resolved", image: [...candidates.values()][0] } : { status: "unresolved" };
}

function ownershipImage(regions: OwnershipRegion[]): OwnershipImage {
  const owner = (region: OwnershipRegion): string => region.kind === "edit" ? region.cl : region.kind;
  return {
    base: regions.flatMap((region) => Array<string>(region.baseLines).fill(owner(region))),
    work: regions.flatMap((region) => Array<string>(region.workLines).fill(owner(region))),
    deletions: regions.filter((region) => region.workLines === 0)
      .map((region) => [owner(region), region.baseStart, region.baseLines, region.workStart]),
  };
}

interface OraclePart {
  start: number;
  end: number;
  sources: Set<number>;
  owners: Set<string>;
  work: Set<number>;
}

function oracleMixedWork(base: string[], before: string[], after: string[], assigned: string[]): OracleWorkResult {
  const source: OraclePart[] = [];
  for (let i = 0; i < assigned.length; i += 1) {
    const last = source.at(-1);
    if (assigned[i] !== "keep" && last?.owners.has(assigned[i])) {
      last.end = i + 1;
    } else {
      const index = source.length;
      source.push({
        start: i, end: i + 1, sources: new Set([index]),
        owners: new Set([assigned[i] === "keep" ? "default" : assigned[i]]), work: new Set(),
      });
    }
  }
  const candidates = new Map<string, OwnershipImage>();
  for (const matching of admissibleMatchings(before, after)) {
    let parts = source.map((part) => ({ ...part, work: new Set<number>() }));
    for (const [old, next] of matching) {
      const part = parts.find((item) => item.start <= old && item.end > old);
      if (!part) {
        throw new Error("reference matching must identify the prior region");
      }
      part.work.add(next);
    }
    let oldStart = 0;
    let newStart = 0;
    const gaps: Array<[number, number, number, number]> = [];
    for (const [oldEnd, newEnd] of [...matching, [before.length, after.length]]) {
      gaps.push([oldStart, oldEnd, newStart, newEnd]);
      if (newEnd > newStart) {
        const consumed = source.flatMap((part, index) =>
          part.start < oldEnd && part.end > oldStart ? [index] : []);
        if (consumed.length === 0) {
          const inside = source.findIndex((part) => part.start < oldStart && part.end > oldStart);
          if (inside >= 0) {
            consumed.push(inside);
          }
        }
        const selected = parts.filter((part) => consumed.some((index) => part.sources.has(index)));
        const merged: OraclePart = {
          start: selected.length > 0 ? Math.min(...selected.map((part) => part.start)) : oldStart,
          end: selected.length > 0 ? Math.max(...selected.map((part) => part.end)) : oldStart,
          sources: new Set(selected.flatMap((part) => [...part.sources])),
          owners: new Set(selected.length > 0 ? selected.flatMap((part) => [...part.owners]) : ["default"]),
          work: new Set(selected.flatMap((part) => [...part.work])),
        };
        for (let next = newStart; next < newEnd; next += 1) {
          merged.work.add(next);
        }
        parts = [...parts.filter((part) => !selected.includes(part)), merged];
      }
      oldStart = oldEnd + 1;
      newStart = newEnd + 1;
    }
    const image: OwnershipImage = {
      base: Array<string>(base.length).fill("default"), work: Array<string>(after.length).fill("default"), deletions: [],
    };
    for (const part of parts) {
      const gap = gaps.find(([start, end]) => start <= part.start && end >= part.end);
      const workStart = part.work.size > 0 ? Math.min(...part.work) : gap?.[2];
      const workEnd = part.work.size > 0 ? Math.max(...part.work) + 1 : workStart;
      if (workStart === undefined || workEnd === undefined || workEnd - workStart !== part.work.size) {
        throw new Error("reference region must have a contiguous current image");
      }
      const preimage = base.slice(part.start, part.end);
      const postimage = after.slice(workStart, workEnd);
      if (preimage.join("") === postimage.join("")) {
        continue;
      }
      if (part.owners.size > 1) {
        return { status: "unresolved" };
      }
      const owner = [...part.owners][0];
      if (owner === "default") {
        continue;
      }
      const normalized = new Map<string, OwnershipImage>();
      for (const pairs of admissibleMatchings(preimage, postimage)) {
        const local: OwnershipImage = {
          base: Array<string>(preimage.length).fill(owner), work: Array<string>(postimage.length).fill(owner), deletions: [],
        };
        let baseStart = 0;
        let postStart = 0;
        for (const [baseEnd, postEnd] of [...pairs, [preimage.length, postimage.length]]) {
          if (baseStart < baseEnd && postStart === postEnd) {
            local.deletions.push([owner, part.start + baseStart, baseEnd - baseStart, workStart + postStart]);
          }
          if (baseEnd < preimage.length) {
            local.base[baseEnd] = "default";
            local.work[postEnd] = "default";
          }
          baseStart = baseEnd + 1;
          postStart = postEnd + 1;
        }
        normalized.set(JSON.stringify(local), local);
      }
      if (normalized.size !== 1) {
        return { status: "unresolved" };
      }
      const local = [...normalized.values()][0];
      image.base.splice(part.start, local.base.length, ...local.base);
      image.work.splice(workStart, local.work.length, ...local.work);
      image.deletions.push(...local.deletions);
    }
    image.deletions.sort((left, right) => left[1] - right[1] || left[3] - right[3]);
    candidates.set(JSON.stringify(image), image);
  }
  return candidates.size === 1 ? { status: "resolved", image: [...candidates.values()][0] } : { status: "unresolved" };
}

function graphEdges(graph: LineCorrespondence): OracleCorrespondence {
  const edges: string[] = [];
  for (let i = 0; i < graph.rows.length; i += 1) {
    const row = graph.rows[i];
    for (let index = 0; index < row.steps.length; index += 1) {
      const j = row.start + index;
      const step = row.steps[index];
      if (step & LINE_EDGE.equal) {
        edges.push(`${i},${j}=${i + 1},${j + 1}`);
      }
      if (step & LINE_EDGE.remove) {
        edges.push(`${i},${j}-${i + 1},${j}`);
      }
      if (step & LINE_EDGE.insert) {
        edges.push(`${i},${j}+${i},${j + 1}`);
      }
      if (step & LINE_EDGE.terminal) {
        edges.push(`${i},${j}!`);
      }
    }
  }
  return {
    distance: graph.distance,
    edges: edges.sort(),
    islands: correspondenceIslands(graph).map((island) =>
      `${island.beforeStart},${island.beforeEnd}/${island.afterStart},${island.afterEnd}`,
    ).sort(),
  };
}

describe("ownership shortest-path correspondence", () => {
  it("agrees with every admissible matching of short repeated-line inputs", () => {
    const inputs: string[][] = [[]];
    for (let length = 1; length <= 3; length += 1) {
      for (const prefix of inputs.filter((input) => input.length === length - 1)) {
        inputs.push([...prefix, "a\n"], [...prefix, "b\n"]);
      }
    }
    for (const before of inputs) {
      for (const after of inputs) {
        assert.deepEqual(
          graphEdges(lineCorrespondence(Buffer.from(before.join("")), Buffer.from(after.join("")))),
          exhaustiveCorrespondence(before, after),
          JSON.stringify([before, after]),
        );
      }
    }
  });

  describe("work ownership transport", () => {
    it("agrees with normalized named ownership across pristine cuts and exact restorations", () => {
      const inputs: string[][] = [[]];
      for (let length = 1; length <= 3; length += 1) {
        for (const prefix of inputs.filter((input) => input.length === length - 1)) {
          for (const token of ["p\n", "q\n", "X\n", "new\n"]) {
            inputs.push([...prefix, token]);
          }
        }
      }
      for (let length = 0; length <= 2; length += 1) {
        const base = ["p\n", "q\n"].slice(0, length);
        for (let code = 0; code < 3 ** length; code += 1) {
          const assigned = base.map((_, index) => ["keep", "A", "B"][Math.floor(code / 3 ** index) % 3]);
          const before = base.map((line, index) => assigned[index] === "keep" ? line : "X\n");
          const previous = checkpoint(base.join(""), before.join(""), assigned.map((cl, index) =>
            cl === "keep" ? keep(index) : edit(`r-${index}`, cl, index)));
          for (const after of inputs) {
            const expected = oracleMixedWork(base, before, after, assigned);
            const result = resolveWorkOwnership(previous, Buffer.from(after.join("")));
            const context = JSON.stringify({ base, before, after, assigned });
            assert.equal(result.status, expected.status, context);
            if (expected.status === "resolved" && result.status === "resolved") {
              const actual = ownershipImage(result.regions);
              assert.deepEqual({
                base: actual.base.map((cl) => cl === "keep" ? "default" : cl),
                work: actual.work.map((cl) => cl === "keep" ? "default" : cl),
                deletions: actual.deletions.filter(([cl]) => cl !== "default"),
              }, expected.image, context);
            }
          }
        }
      }
    });

    it("agrees with normalized owner results for every short assigned tape", () => {
      const inputs: string[][] = [[]];
      for (let length = 1; length <= 3; length += 1) {
        for (const prefix of inputs.filter((input) => input.length === length - 1)) {
          inputs.push([...prefix, "a\n"], [...prefix, "b\n"]);
        }
      }
      for (const before of inputs) {
        for (let code = 0; code < 3 ** before.length; code += 1) {
          const assigned = before.map((_, index) => ["A", "B", "default"][Math.floor(code / 3 ** index) % 3]);
          const previous = checkpoint(before.map((_, index) => `base-${index}\n`).join(""), before.join(""),
            assigned.map((cl, index) => edit(`r-${index}`, cl, index)));
          const snapshot = JSON.stringify(previous);
          for (const after of inputs) {
            const expected = oracleAssignedWork(before, after, assigned);
            const result = resolveWorkOwnership(previous, Buffer.from(after.join("")));
            const context = JSON.stringify({ before, after, assigned });
            assert.equal(result.status, expected.status, context);
            if (expected.status === "resolved" && result.status === "resolved") {
              assert.deepEqual(ownershipImage(result.regions), expected.image, context);
            } else if (result.status === "unresolved") {
              assert.deepEqual(result.previous, previous, context);
            }
            assert.equal(JSON.stringify(previous), snapshot, context);
          }
        }
      }
    });

    it("keeps all three owners when a shared file's first owned edit changes", () => {
      const previous = checkpoint("1\n2\n3\n4\n5\n6\n7\n", "1\nB\n3\nD\n5\nF\n7\n", [
        keep(0), edit("a", "A", 1), keep(2), edit("b", "B", 3), keep(4), edit("d", "default", 5), keep(6),
      ]);
      const work = Buffer.from("1\nC\n3\nD\n5\nF\n7\n");
      const result = resolveWorkOwnership(previous, work);
      assert.deepEqual(owners(result.regions), [["A"], ["B"], ["default"]]);
      assert.equal(result.status, "resolved");
      if (result.status === "resolved") {
        assert.equal(result.nextCheckpoint.work, work.toString("base64"));
      }
    });

    it("keeps a neighboring new change in default inside one presentation block", () => {
      const previous = checkpoint("a\nb\nc\n", "a\nB\nc\n", [keep(0), edit("a", "A", 1), keep(2)]);
      const result = resolveWorkOwnership(previous, Buffer.from("a\nB\nC\n"));
      assert.deepEqual(owners(result.regions), [["A"], ["default"]]);
    });

    it("treats equivalent adjacent subdivisions of one owner as one region", () => {
      const previous = checkpoint("a\nb\n", "A\nB\n", [edit("a1", "A", 0), edit("a2", "A", 1)]);
      const result = resolveWorkOwnership(previous, Buffer.from("A\nX\nB\n"));
      assert.deepEqual(owners(result.regions), [["A"]]);
    });

    it("splits a restored interior line back to keep without changing its named neighbors", () => {
      const previous = checkpoint("a\nb\nc\n", "A\nB\nC\n", [edit("a", "A", 0, 3)]);
      const result = resolveWorkOwnership(previous, Buffer.from("A\nb\nC\n"));
      assert.deepEqual(result.regions.map(({ kind, baseStart, baseLines, workStart, workLines }) =>
        [kind, baseStart, baseLines, workStart, workLines]), [
        ["edit", 0, 1, 0, 1], ["keep", 1, 1, 1, 1], ["edit", 2, 1, 2, 1],
      ]);
      assert.deepEqual(owners(result.regions), [["A"], ["A"]]);
    });

    it("retains both prior claims when a replacement consumes two owners", () => {
      const previous = checkpoint("a\nb\n", "A\nB\n", [edit("a", "A", 0), edit("b", "B", 1)]);
      const result = resolveWorkOwnership(previous, Buffer.from("X\nY\n"));
      assert.deepEqual(owners(result.regions), [["A", "B"]]);
      assert.equal(result.regions[0].kind, "unresolved");
      assert.equal(result.status, "unresolved");
      if (result.status === "unresolved") {
        assert.deepEqual(result.previous, previous);
      }
    });

    it("includes pristine content in a mixed-boundary ambiguity instead of giving it to its neighbor", () => {
      const previous = checkpoint("a\nb\n", "A\nb\n", [edit("a", "A", 0), keep(1)]);
      const result = resolveWorkOwnership(previous, Buffer.from("X\nY\n"));
      assert.deepEqual(owners(result.regions), [["A", "default"]]);
    });

    it("keeps duplicate-edit ownership ambiguous when either original edit can survive", () => {
      const previous = checkpoint("a\nb\n", "B\nB\n", [edit("a", "A", 0), edit("b", "B", 1)]);
      const result = resolveWorkOwnership(previous, Buffer.from("B\n"));
      assert.deepEqual(owners(result.regions), [["A", "B"]]);
    });

    it("consumes an observed disappearance so a later identical edit starts in default", () => {
      const previous = checkpoint("a\nb\n", "A\nb\n", [edit("a", "A", 0), keep(1)]);
      const restored = resolveWorkOwnership(previous, Buffer.from("a\nb\n"));
      assert.deepEqual(restored.regions.map((region) => region.kind), ["keep"]);
      if (restored.status !== "resolved") {
        throw new Error("exact restoration must produce a checkpoint");
      }
      assert.deepEqual(owners(resolveWorkOwnership(restored.nextCheckpoint, Buffer.from("A\nb\n")).regions), [["default"]]);
    });

    it("keeps an EOF deletion after an adjacent replacement regardless of insert/delete ordering", () => {
      const previous = checkpoint("a\nb\n", "A\n", [edit("b", "B", 0), edit("a", "A", 1, 1, 1, 0)]);
      const result = resolveWorkOwnership(previous, Buffer.from("C\n"));
      assert.deepEqual(result.regions.map((region) => [
        region.kind, region.kind === "edit" ? region.cl : "unresolved",
        region.baseStart, region.baseLines, region.workStart, region.workLines,
      ]), [
        ["edit", "B", 0, 1, 0, 1],
        ["edit", "A", 1, 1, 1, 0],
      ]);
    });

    it("keeps an occupied deletion anchor unresolved inside a same-owner replacement", () => {
      const previous = checkpoint("a\nb\nc\n", "A\nC\n", [
        edit("left", "A", 0), edit("deleted", "A", 1, 1, 1, 0), edit("right", "A", 2, 1, 1, 1),
      ]);
      const result = resolveWorkOwnership(previous, Buffer.from("X\nY\n"));
      assert.equal(result.status, "unresolved");
    });

    it("restores every unique deletion subset while retaining the other ordered owners", () => {
      const base = ["a\n", "b\n", "c\n", "d\n"];
      const assigned = ["A", "B", "A", "B"];
      const previous = checkpoint(base.join(""), "", assigned.map((cl, index) => edit(`deleted-${index}`, cl, index, 1, 0, 0)));
      for (let mask = 1; mask < 2 ** base.length; mask += 1) {
        const selected = base.map((_, index) => Boolean(mask & (1 << index)));
        const result = resolveWorkOwnership(previous, Buffer.from(base.filter((_, index) => selected[index]).join("")));
        let nextLine = 0;
        const expected = selected.map((restored, index) => restored
          ? ["keep", "keep", index, nextLine++, 1]
          : ["edit", assigned[index], index, nextLine, 0]);
        const actual = result.regions.flatMap((region) => Array.from({ length: region.baseLines }, (_, offset) => [
          region.kind, region.kind === "edit" ? region.cl : "keep", region.baseStart + offset,
          region.workStart + (region.kind === "keep" ? offset : 0), region.kind === "keep" ? 1 : region.workLines,
        ]));
        assert.deepEqual(actual, expected, `restored subset ${mask}`);
      }
    });

    it("preserves every deletion claim when occupied text has no unique restoration", () => {
      for (const [base, work] of [["a\nb\n", "new\n"], ["a\na\n", "a\n"]]) {
        const previous = checkpoint(base, "", [edit("a", "A", 0, 1, 0, 0), edit("b", "B", 1, 1, 0, 0)]);
        const result = resolveWorkOwnership(previous, Buffer.from(work));
        assert.deepEqual(owners(result.regions), [["A", "B", "default"]]);
        assert.equal(result.status, "unresolved");
        if (result.status === "unresolved") {
          assert.deepEqual(result.previous, previous);
        }
      }
    });

    it("gives identical results for an unseen undo and recreation and an unchanged edit", () => {
      const previous = checkpoint("a\n", "A\n", [edit("a", "A", 0)]);
      const unchanged = Buffer.from("A\n");
      const unseenHistory = Buffer.from("a\n");
      Buffer.from("A\n").copy(unseenHistory);
      const direct = resolveWorkOwnership(previous, unchanged);
      const recreated = resolveWorkOwnership(previous, unseenHistory);
      assert.deepEqual(recreated, direct);
      assert.deepEqual(owners(recreated.regions), [["A"]]);
      assert.equal(recreated.status, "resolved");
    });
  });

  it("uses complete line bytes for mixed EOL and final-line correspondence", () => {
    const before = ["a\r\n", "b\n", "c"];
    const after = ["a\n", "b\n", "c\n"];
    assert.deepEqual(
      graphEdges(lineCorrespondence(Buffer.from(before.join("")), Buffer.from(after.join("")))),
      exhaustiveCorrespondence(before, after),
    );
  });
});

describe("external base ownership transport", () => {
  const previous = checkpoint("s\nb\nx\nb\ny\n", "s\nB\nx\nB\ny\n", [
    keep(0), edit("a", "A", 1), keep(2), edit("b", "B", 3), keep(4),
  ]);
  const identity = (base: string) => ({
    commit: "c".repeat(40), blob: "d".repeat(40), digest: createHash("sha256").update(base).digest("hex"),
  });

  it("agrees with every short matching for pre-images and insertion anchors", () => {
    const inputs: string[][] = [[]];
    for (let length = 1; length <= 3; length += 1) {
      for (const prefix of inputs.filter((input) => input.length === length - 1)) {
        inputs.push([...prefix, "a\n"], [...prefix, "b\n"]);
      }
    }
    for (const before of inputs) {
      for (const after of inputs) {
        for (let start = 0; start <= before.length; start += 1) {
          for (let count = 0; count <= before.length - start; count += 1) {
            const end = start + count;
            const original = checkpoint(before.join(""), [...before.slice(0, start), "OWNED\n", ...before.slice(end)].join(""), [
              ...(start > 0 ? [keep(0, start)] : []),
              edit("a", "A", start, count, start, 1),
              ...(end < before.length ? [keep(end, before.length - end, start + 1)] : []),
            ]);
            const snapshot = JSON.stringify(original);
            const expected = oracleBasePlacement(before, after, start, count);
            const result = transportBaseOwnership(original, identity(after.join("")), Buffer.from(after.join("")));
            const context = JSON.stringify({ before, after, start, count });
            assert.equal(result.status, expected.status === "mapped" ? "transported" : "unresolved", context);
            if (expected.status === "mapped" && result.status === "transported") {
              assert.deepEqual(result.placements, [{ regionId: "a", baseStart: expected.start }], context);
              assert.equal(result.checkpoint.work, Buffer.from([
                ...after.slice(0, expected.start), "OWNED\n", ...after.slice(expected.start + count),
              ].join("")).toString("base64"), context);
            } else if (result.status === "unresolved") {
              assert.deepEqual(result.unresolved, [{
                regionId: "a", claims: [{ id: "a", cl: "A" }],
                reason: expected.status === "overlap" ? "base-overlap" : "base-ambiguous",
              }], context);
              assert.deepEqual(result.previous, original, context);
            }
            assert.equal(JSON.stringify(original), snapshot, context);
          }
        }
      }
    }
  });

  it("transports duplicate patches after one or two new prefix lines without swapping owners", () => {
    for (const shift of [1, 2]) {
      const prefix = "prefix\n".repeat(shift);
      const base = `${prefix}s\nb\nx\nb\ny\n`;
      const result = transportBaseOwnership(previous, identity(base), Buffer.from(base));
      assert.equal(result.status, "transported");
      if (result.status !== "transported") {
        throw new Error("disjoint prefix change must transport");
      }
      assert.deepEqual(owners(result.checkpoint.regions), [["A"], ["B"]]);
      assert.equal(result.checkpoint.work, Buffer.from(`${prefix}s\nB\nx\nB\ny\n`).toString("base64"));
      assert.deepEqual(result.placements, [{ regionId: "a", baseStart: shift + 1 }, { regionId: "b", baseStart: shift + 3 }]);
    }
  });

  it("identifies only the overlapping pre-image and retains its prior evidence", () => {
    const base = "s\nc\nx\nb\ny\n";
    const result = transportBaseOwnership(previous, identity(base), Buffer.from(base));
    assert.equal(result.status, "unresolved");
    if (result.status === "unresolved") {
      assert.deepEqual(result.unresolved, [{ regionId: "a", claims: [{ id: "a", cl: "A" }], reason: "base-overlap" }]);
      assert.deepEqual(result.placements, [{ regionId: "b", baseStart: 3 }]);
      assert.deepEqual(result.previous, previous);
    }
  });

  it("reports all ambiguous pre-image correspondence instead of reusing its old position", () => {
    const original = checkpoint("a\n", "A\n", [edit("a", "A", 0)]);
    const base = "a\na\n";
    const result = transportBaseOwnership(original, identity(base), Buffer.from(base));
    assert.equal(result.status, "unresolved");
    if (result.status === "unresolved") {
      assert.deepEqual(result.unresolved, [{ regionId: "a", claims: [{ id: "a", cl: "A" }], reason: "base-ambiguous" }]);
    }
  });

  it("keeps a disjoint HEAD change pristine while a local undo becomes default work", () => {
    const original = checkpoint("a\nb\n", "A\nb\n", [edit("a", "A", 0), keep(1)]);
    const base = "a\nB\n";
    const result = transportBaseOwnership(original, identity(base), Buffer.from(base));
    assert.equal(result.status, "transported");
    if (result.status === "transported") {
      assert.equal(result.checkpoint.work, Buffer.from("A\nB\n").toString("base64"));
      assert.deepEqual(owners(resolveWorkOwnership(result.checkpoint, Buffer.from("A\nb\n")).regions), [["A"], ["default"]]);
    }
  });
});
