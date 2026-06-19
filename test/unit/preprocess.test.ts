import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { preprocessArgv } from "../../src/grammar/preprocess.js";

describe("preprocessArgv", () => {
  it("defaults to JSON format with no globals (agentic-first)", () => {
    const { globals, remaining } = preprocessArgv(["status"]);
    assert.equal(globals.outputFormat, "json");
    assert.deepEqual(remaining, ["status"]);
  });

  it("strips --text and sets text format (the human bypass)", () => {
    const { globals, remaining } = preprocessArgv(["--text", "status"]);
    assert.equal(globals.outputFormat, "text");
    assert.deepEqual(remaining, ["status"]);
  });

  it("strips -ztag and sets ztag format", () => {
    const { globals, remaining } = preprocessArgv(["-ztag", "opened"]);
    assert.equal(globals.outputFormat, "ztag");
    assert.deepEqual(remaining, ["opened"]);
  });

  it("strips -Mj and sets json format", () => {
    const { globals, remaining } = preprocessArgv(["-Mj", "files", "x"]);
    assert.equal(globals.outputFormat, "json");
    assert.deepEqual(remaining, ["files", "x"]);
  });

  it("strips --json and sets json format", () => {
    const { globals } = preprocessArgv(["--json", "status"]);
    assert.equal(globals.outputFormat, "json");
  });

  it("strips -u <user>", () => {
    const { globals, remaining } = preprocessArgv(["-u", "alice", "status"]);
    assert.equal(globals.user, "alice");
    assert.deepEqual(remaining, ["status"]);
  });

  it("does NOT strip -d (collides with per-command -d <description>)", () => {
    const { globals, remaining } = preprocessArgv(["change", "-d", "wip"]);
    assert.equal(globals.workingDir, undefined);
    assert.deepEqual(remaining, ["change", "-d", "wip"]);
  });

  it("translates SD-style multi-char short flags to long flags", () => {
    const { remaining } = preprocessArgv(["opened", "-Xy", "x"]);
    assert.deepEqual(remaining, ["opened", "--Xy", "x"]);
  });

  it("leaves single-char short flags alone", () => {
    const { remaining } = preprocessArgv(["opened", "-a"]);
    assert.deepEqual(remaining, ["opened", "-a"]);
  });

  it("does NOT eat the token after -p (reclaimed for per-command use, e.g. `sd opened -p`)", () => {
    const { globals, remaining } = preprocessArgv(["opened", "-p", "-c", "1234.1"]);
    assert.equal(globals.port, undefined, "globals.port must not be set");
    assert.deepEqual(remaining, ["opened", "-p", "-c", "1234.1"]);
  });
});
