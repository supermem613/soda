import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { globToRegex } from "../../src/commands/files.js";

describe("globToRegex", () => {
  it("converts ... to .*", () => {
    const r = globToRegex("src/...");
    assert.ok(r.test("src/foo/bar.ts"));
    assert.ok(r.test("src/x"));
  });

  it("converts * to [^/]*", () => {
    const r = globToRegex("*.ts");
    assert.ok(r.test("foo.ts"));
    assert.equal(r.test("a/foo.ts"), false);
  });

  it("escapes literal dots", () => {
    const r = globToRegex("foo.bar");
    assert.ok(r.test("foo.bar"));
    assert.equal(r.test("fooXbar"), false);
  });

  it("? matches single char", () => {
    const r = globToRegex("a?b");
    assert.ok(r.test("axb"));
    assert.equal(r.test("axxb"), false);
  });
});
