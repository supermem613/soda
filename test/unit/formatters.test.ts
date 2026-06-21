import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { formatResult, formatErrorJson } from "../../src/formatters/index.js";
import { ResultSet } from "../../src/domain/ResultSet.js";
import { SodaError } from "../../src/errors.js";

describe("formatters", () => {
  it("json format emits {ok, command, data[]}", () => {
    const rs = new ResultSet("test");
    rs.addRecord([{ tag: "a", value: "x" }]);
    const parsed = JSON.parse(formatResult(rs));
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
    const parsed = JSON.parse(formatResult(rs));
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
});
