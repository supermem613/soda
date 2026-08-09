import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import {
  applyMetadataMutation,
  metadataForEmit,
  readSidequestMetadata,
  validateSidequestMetadata,
} from "../../src/sidequest/metadata.js";

describe("sidequest metadata lifecycle helpers", () => {
  it("CAS refuses when if-match value differs", () => {
    const result = applyMetadataMutation(
      { k1: "old" },
      { set: { k1: "new" }, ifMatch: { k1: "stale" } },
    );
    assert.equal(result.ok, false);
    if (result.ok) {
      return;
    }
    assert.equal(result.casFailed, true);
    assert.match(result.reason, /CAS failed/i);
  });

  it("CAS allows update when if-match equals current", () => {
    const result = applyMetadataMutation(
      { k1: "old", k2: "keep" },
      { set: { k1: "new" }, ifMatch: { k1: "old" } },
    );
    assert.equal(result.ok, true);
    if (!result.ok) {
      return;
    }
    assert.deepEqual(result.metadata, { k1: "new", k2: "keep" });
  });

  it("clear removes the bag", () => {
    const result = applyMetadataMutation({ k1: "v" }, { clear: true });
    assert.equal(result.ok, true);
    if (!result.ok) {
      return;
    }
    assert.equal(result.metadata, undefined);
  });

  it("unset drops keys and normalizes empty bags away", () => {
    const result = applyMetadataMutation({ k1: "v" }, { unset: ["k1"] });
    assert.equal(result.ok, true);
    if (!result.ok) {
      return;
    }
    assert.equal(result.metadata, undefined);
  });

  it("read path treats missing metadata as empty without throwing", () => {
    assert.deepEqual(readSidequestMetadata({}), {});
    assert.deepEqual(readSidequestMetadata(undefined), {});
    assert.deepEqual(readSidequestMetadata({ metadata: { a: "1" } }), { a: "1" });
  });

  it("emit sorts keys and returns null for empty bags", () => {
    assert.equal(metadataForEmit(undefined), null);
    assert.deepEqual(metadataForEmit({ b: "2", a: "1" }), { a: "1", b: "2" });
  });

  it("mutation still enforces bounds on the whole write", () => {
    const huge = "x".repeat(1025);
    const result = applyMetadataMutation({}, { set: { k: huge } });
    assert.equal(result.ok, false);
    if (result.ok) {
      return;
    }
    assert.match(result.reason, /per-value byte cap/i);
  });

  it("validate still accepts key-agnostic placeholders only", () => {
    const result = validateSidequestMetadata({ hostLike: "copilot", sessionLike: "s1" });
    assert.equal(result.ok, true);
  });
});
