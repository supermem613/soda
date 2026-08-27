import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import {
  SIDEQUEST_METADATA_MAX_KEY_BYTES,
  SIDEQUEST_METADATA_MAX_PAIRS,
  SIDEQUEST_METADATA_MAX_TOTAL_BYTES,
  SIDEQUEST_METADATA_MAX_VALUE_BYTES,
  validateSidequestMetadata,
} from "../../src/sidequest/metadata.js";

function utf8OfLength(byteLength: number, fill = "a"): string {
  assert.equal(Buffer.byteLength(fill, "utf8"), 1, "fill must be one UTF-8 byte");
  return fill.repeat(byteLength);
}

describe("validateSidequestMetadata bounds", () => {
  it("accepts an entry with no metadata at all", () => {
    assert.deepEqual(validateSidequestMetadata(undefined), { ok: true, metadata: undefined });
    assert.deepEqual(validateSidequestMetadata(null), { ok: true, metadata: undefined });
  });

  it("accepts an empty bag and normalizes it away", () => {
    assert.deepEqual(validateSidequestMetadata({}), { ok: true, metadata: undefined });
  });

  it("accepts opaque string pairs under the provisional caps", () => {
    const key = "k1";
    const value = "v1";
    const result = validateSidequestMetadata({ [key]: value });
    assert.equal(result.ok, true);
    if (!result.ok) {
      return;
    }
    assert.deepEqual(result.metadata, { [key]: value });
  });

  it("validateSidequestMetadata refuses a value whose UTF-8 byte length exceeds the per-value cap", () => {
    // Spec constants are the only hand-typed numbers; lengths come from Buffer.byteLength.
    assert.equal(SIDEQUEST_METADATA_MAX_VALUE_BYTES, 1024, "provisional per-value cap is the documented 1KiB contract");
    const value = utf8OfLength(SIDEQUEST_METADATA_MAX_VALUE_BYTES + 1);
    assert.equal(Buffer.byteLength(value, "utf8"), SIDEQUEST_METADATA_MAX_VALUE_BYTES + 1);
    const result = validateSidequestMetadata({ k1: value });
    assert.equal(result.ok, false);
    if (result.ok) {
      return;
    }
    assert.match(result.reason, /value|byte|cap|limit|1024/i);
  });

  it("refuses a key whose UTF-8 byte length exceeds the per-key cap", () => {
    assert.equal(SIDEQUEST_METADATA_MAX_KEY_BYTES, 1024, "provisional per-key cap is the documented 1KiB contract");
    const key = utf8OfLength(SIDEQUEST_METADATA_MAX_KEY_BYTES + 1);
    assert.equal(Buffer.byteLength(key, "utf8"), SIDEQUEST_METADATA_MAX_KEY_BYTES + 1);
    const result = validateSidequestMetadata({ [key]: "ok" });
    assert.equal(result.ok, false);
    if (result.ok) {
      return;
    }
    assert.match(result.reason, /key|byte|cap|limit|1024/i);
  });

  it("refuses more pairs than the provisional pair-count budget", () => {
    const bag: Record<string, string> = {};
    for (let i = 0; i < SIDEQUEST_METADATA_MAX_PAIRS + 1; i++) {
      bag[`k${i}`] = "v";
    }
    assert.equal(Object.keys(bag).length, SIDEQUEST_METADATA_MAX_PAIRS + 1);
    const result = validateSidequestMetadata(bag);
    assert.equal(result.ok, false);
    if (result.ok) {
      return;
    }
    assert.match(result.reason, /pair|count|budget|limit/i);
  });

  it("refuses a bag whose total UTF-8 key+value bytes exceed the total budget", () => {
    // Build pairs whose combined UTF-8 size exceeds the total budget while
    // staying under per-key/per-value and pair-count caps.
    const pairs: Record<string, string> = {};
    let total = 0;
    let i = 0;
    const chunk = utf8OfLength(Math.min(SIDEQUEST_METADATA_MAX_VALUE_BYTES, 512));
    while (total <= SIDEQUEST_METADATA_MAX_TOTAL_BYTES && i < SIDEQUEST_METADATA_MAX_PAIRS) {
      const key = `p${i}`;
      pairs[key] = chunk;
      total += Buffer.byteLength(key, "utf8") + Buffer.byteLength(chunk, "utf8");
      i++;
    }
    assert.ok(total > SIDEQUEST_METADATA_MAX_TOTAL_BYTES, "fixture must exceed total budget");
    assert.ok(Object.keys(pairs).length <= SIDEQUEST_METADATA_MAX_PAIRS);
    const result = validateSidequestMetadata(pairs);
    assert.equal(result.ok, false);
    if (result.ok) {
      return;
    }
    assert.match(result.reason, /total|budget|byte/i);
  });

  it("refuses non-string values without truncating or coercing", () => {
    const result = validateSidequestMetadata({ k1: /* SAFETY: asserted as string. */ 12 as string });
    assert.equal(result.ok, false);
  });

  it("is key-agnostic: placeholder keys only, no reserved-name behavior", () => {
    const result = validateSidequestMetadata({ alpha: "1", beta: "2" });
    assert.equal(result.ok, true);
    if (!result.ok) {
      return;
    }
    assert.deepEqual(result.metadata, { alpha: "1", beta: "2" });
  });
});
