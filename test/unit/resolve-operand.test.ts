import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { DEFAULT_CL, type PendingState } from "../../src/domain/types.js";
import { SodaError } from "../../src/errors.js";
import { resolvePendingClOperand, resolveShelfOperand } from "../../src/workspace/resolveOperand.js";

function pendingWith(filesByCl: Record<string, number>): PendingState {
  const now = new Date(0).toISOString();
  const changelists: PendingState["changelists"] = {};
  for (const [cl, count] of Object.entries(filesByCl)) {
    changelists[cl] = {
      description: cl,
      files: Array.from({ length: count }, (_, index) => ({
        workspacePath: `f${index}.txt`,
        depotPath: `//depot/f${index}.txt`,
        action: "edit" as const,
        type: "text",
        haveRev: "0",
        openedAt: now,
      })),
      createdAt: now,
      updatedAt: now,
    };
  }
  if (!changelists[DEFAULT_CL]) {
    changelists[DEFAULT_CL] = {
      description: "default",
      files: [],
      createdAt: now,
      updatedAt: now,
    };
  }
  return { version: 3, changelists };
}

describe("resolvePendingClOperand", () => {
  it("returns an explicit operand without inference", () => {
    const result = resolvePendingClOperand("fix-auth", pendingWith({ default: 2, "fix-auth": 1 }));
    assert.deepEqual(result, { cl: "fix-auth", inferred: false });
  });

  it("prefers a non-empty default when the operand is omitted", () => {
    const result = resolvePendingClOperand(undefined, pendingWith({ default: 2, other: 3 }));
    assert.deepEqual(result, { cl: DEFAULT_CL, inferred: true });
  });

  it("selects the sole non-empty pending CL when default is empty", () => {
    const result = resolvePendingClOperand(undefined, pendingWith({ default: 0, "step-1": 2 }));
    assert.deepEqual(result, { cl: "step-1", inferred: true });
  });

  it("refuses when default is empty and multiple non-empty CLs exist", () => {
    assert.throws(
      () => resolvePendingClOperand(undefined, pendingWith({ default: 0, a: 1, b: 1 }), { commandHint: "sd shelf save" }),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.match(err.sdMessage, /ambiguous pending changelist/i);
        assert.match(err.sdMessage, /\ba\b/);
        assert.match(err.sdMessage, /\bb\b/);
        assert.ok(err.hint);
        assert.match(err.hint!, /sd shelf save a/);
        return true;
      },
    );
  });

  it("refuses when no non-empty pending CL exists", () => {
    assert.throws(
      () => resolvePendingClOperand(undefined, pendingWith({ default: 0 })),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.match(err.sdMessage, /no opened files|no non-empty pending changelist/i);
        return true;
      },
    );
  });
});

describe("resolveShelfOperand", () => {
  it("returns an explicit shelf id without inference", () => {
    const result = resolveShelfOperand("s-abcdefghij", [{ id: "s-abcdefghij" }, { id: "s-klmnopqrst" }]);
    assert.deepEqual(result, { id: "s-abcdefghij", inferred: false });
  });

  it("selects the sole shelf when the operand is omitted", () => {
    const result = resolveShelfOperand(undefined, [{ id: "s-onlyshelf0" }]);
    assert.deepEqual(result, { id: "s-onlyshelf0", inferred: true });
  });

  it("refuses when multiple shelves exist and the id is omitted", () => {
    assert.throws(
      () => resolveShelfOperand(undefined, [{ id: "s-aaaaaaaaaa" }, { id: "s-bbbbbbbbbb" }]),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.match(err.sdMessage, /ambiguous shelf/i);
        assert.match(err.sdMessage, /s-aaaaaaaaaa/);
        assert.match(err.sdMessage, /s-bbbbbbbbbb/);
        assert.ok(err.hint);
        assert.match(err.hint!, /shelf (restore|show) s-/);
        return true;
      },
    );
  });

  it("refuses when no shelves exist and the id is omitted", () => {
    assert.throws(
      () => resolveShelfOperand(undefined, []),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.match(err.sdMessage, /no shelf/i);
        return true;
      },
    );
  });
});
