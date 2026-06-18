import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { SodaError, notInRepo, fileNotOpened, fileAlreadyOpened } from "../../src/errors.js";

describe("errors", () => {
  it("SodaError defaults exitCode to 1", () => {
    const e = new SodaError({ sdMessage: "x" });
    assert.equal(e.exitCode, 1);
    assert.equal(e.sdMessage, "x");
  });

  it("notInRepo produces a hint", () => {
    const e = notInRepo("/some/where");
    assert.ok(e.sdMessage.includes("not in a git repository"));
    assert.ok(e.hint);
  });

  it("fileAlreadyOpened message has action + cl", () => {
    const e = fileAlreadyOpened("src/x.txt", "edit", "1234.5");
    assert.ok(e.sdMessage.includes("edit"));
    assert.ok(e.sdMessage.includes("1234.5"));
  });

  it("fileNotOpened includes the file path", () => {
    const e = fileNotOpened("src/y.txt");
    assert.ok(e.sdMessage.includes("src/y.txt"));
  });
});
