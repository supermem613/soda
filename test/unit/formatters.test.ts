import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { formatResult, formatErrorJson } from "../../src/formatters/index.js";
import { ResultSet } from "../../src/domain/ResultSet.js";
import { SodaError } from "../../src/errors.js";

describe("formatters", () => {
  it("text format uses sdText when present", () => {
    const rs = new ResultSet("test");
    rs.addRecord([{ tag: "a", value: "x" }], "preformatted");
    assert.equal(formatResult(rs, "text"), "preformatted\n");
  });

  it("text format falls back to joined values when no sdText", () => {
    const rs = new ResultSet("test");
    rs.addRecord([{ tag: "a", value: "x" }, { tag: "b", value: "y" }]);
    assert.equal(formatResult(rs, "text"), "x y\n");
  });

  it("ztag format emits ... <tag> <value>", () => {
    const rs = new ResultSet("test");
    rs.addRecord([{ tag: "depotFile", value: "//depot/x" }, { tag: "rev", value: 1 }]);
    const out = formatResult(rs, "ztag");
    assert.ok(out.includes("... depotFile //depot/x"));
    assert.ok(out.includes("... rev 1"));
  });

  it("json format emits {ok, command, data[]}", () => {
    const rs = new ResultSet("test");
    rs.addRecord([{ tag: "a", value: "x" }]);
    const parsed = JSON.parse(formatResult(rs, "json"));
    assert.equal(parsed.ok, true);
    assert.equal(parsed.command, "test");
    assert.deepEqual(parsed.data, [{ a: "x" }]);
  });

  it("json format accumulates repeated tags into an array (lossless)", () => {
    const rs = new ResultSet("apply");
    rs.addRecord([
      { tag: "depotFile", value: "//depot/a" },
      { tag: "depotFile", value: "//depot/b" },
      { tag: "change", value: "fix-auth" },
    ]);
    const parsed = JSON.parse(formatResult(rs, "json"));
    assert.deepEqual(parsed.data, [
      { depotFile: ["//depot/a", "//depot/b"], change: "fix-auth" },
    ]);
  });

  it("error JSON includes ok=false, error, hint", () => {
    const e = new SodaError({ sdMessage: "boom", hint: "fix it" });
    const parsed = JSON.parse(formatErrorJson("test", e));
    assert.equal(parsed.ok, false);
    assert.equal(parsed.error, "boom");
    assert.equal(parsed.hint, "fix it");
  });

  it("marshal format throws SodaError (deferred)", () => {
    const rs = new ResultSet("test");
    assert.throws(() => formatResult(rs, "marshal"), SodaError);
  });
});
