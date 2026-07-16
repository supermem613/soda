import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { generateShelfId, isValidShelfId, mintShelfId } from "../../src/workspace/shelfId.js";

const SHELF_ID_RE = /^s-[0-9a-hjkmnp-tv-z]{10}$/;

describe("shelf id contract", () => {
  it("generateShelfId returns a valid id on multiple calls", () => {
    const ids = Array.from({ length: 5 }, () => generateShelfId());
    for (const id of ids) {
      assert.match(id, SHELF_ID_RE);
      assert.equal(isValidShelfId(id), true, `expected ${id} to be treated as valid`);
    }
  });

  it("isValidShelfId accepts a freshly generated id", () => {
    const id = generateShelfId();
    assert.equal(isValidShelfId(id), true);
  });

  it("isValidShelfId rejects invalid shelf ids", () => {
    const invalidIds = [
      "src",
      generateShelfId().toUpperCase(),
      "s-123456789",
      "s-12345678901",
      "s-iiiiiiiiii",
    ];

    for (const id of invalidIds) {
      assert.equal(isValidShelfId(id), false, `expected ${id} to be rejected`);
    }
  });

  it("mintShelfId retries past collisions and returns a fresh valid id", () => {
    const taken = new Set(["s-0000000000", "s-1111111111", "s-2222222222"]);
    const id = mintShelfId((candidate) => taken.has(candidate));

    assert.equal(isValidShelfId(id), true);
    assert.equal(taken.has(id), false, `expected minted id ${id} to be outside the taken set`);
  });
});
