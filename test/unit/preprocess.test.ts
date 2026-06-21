import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { preprocessArgv } from "../../src/grammar/preprocess.js";

describe("preprocessArgv", () => {
  it("passes the command through with no format globals (soda is JSON-only)", () => {
    const { globals, remaining } = preprocessArgv(["status"]);
    assert.deepEqual(remaining, ["status"]);
    assert.equal("outputFormat" in globals, false, "there is no output format to select");
  });

  it("no longer consumes --text as a global; it passes through so commander rejects it", () => {
    const { remaining } = preprocessArgv(["--text", "status"]);
    assert.ok(remaining.includes("--text"), "--text is not stripped");
  });

  it("no longer consumes -ztag as a global; it passes through", () => {
    const { remaining } = preprocessArgv(["-ztag", "opened"]);
    // -ztag is translated to a commander long flag, not consumed as a format.
    assert.ok(remaining.includes("--ztag"), "-ztag is not consumed as a format global");
  });

  it("no longer consumes -Mj as a global; it passes through", () => {
    const { remaining } = preprocessArgv(["-Mj", "files", "x"]);
    assert.ok(remaining.includes("--Mj"), "-Mj is not consumed as a format global");
  });

  it("no longer consumes --json as a global; it passes through", () => {
    const { remaining } = preprocessArgv(["--json", "status"]);
    assert.ok(remaining.includes("--json"), "--json is not stripped as a format global");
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
