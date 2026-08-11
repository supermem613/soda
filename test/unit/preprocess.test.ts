import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { preprocessArgv } from "../../src/grammar/preprocess.js";
import { SodaError } from "../../src/errors.js";

describe("preprocessArgv", () => {
  it("passes the command through with no format globals (soda is JSON-only)", () => {
    const { globals, remaining } = preprocessArgv(["status"]);
    assert.deepEqual(remaining, ["status"]);
    assert.equal("outputFormat" in globals, false, "there is no output format to select");
  });

  it("enables perf via -z", () => {
    const { globals, remaining } = preprocessArgv(["-z", "status"]);
    assert.equal(globals.perfEnabled, true);
    assert.deepEqual(remaining, ["status"]);
  });

  it("keeps sidequest -z for sparse paths", () => {
    const { globals, remaining } = preprocessArgv(["sidequest", "start", "feature", "-z", "src"]);
    assert.equal(globals.perfEnabled, undefined);
    assert.deepEqual(remaining, ["sidequest", "start", "feature", "-z", "src"]);
  });

  it("enables verbose via -Z", () => {
    const { globals, remaining } = preprocessArgv(["-Z", "status"]);
    assert.equal(globals.verbose, true);
    assert.deepEqual(remaining, ["status"]);
  });

  it("rejects public --name tokens with EFLAG", () => {
    assert.throws(
      () => preprocessArgv(["--text", "status"]),
      (err: unknown) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /--text/);
        return true;
      },
    );
  });

  it("rejects multi-character single-dash flags with EFLAG", () => {
    assert.throws(
      () => preprocessArgv(["-ztag", "opened"]),
      (err: unknown) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /-ztag/);
        return true;
      },
    );
  });

  it("does not consume removed ceremony globals -u -P -M", () => {
    const { globals, remaining } = preprocessArgv([
      "-u",
      "alice",
      "-P",
      "secret",
      "-M",
      "10",
      "status",
    ]);
    assert.equal(globals.user, undefined);
    assert.equal(globals.password, undefined);
    assert.equal(globals.maxResults, undefined);
    assert.deepEqual(remaining, ["-u", "alice", "-P", "secret", "-M", "10", "status"]);
  });

  it("does NOT strip -d (command-local text family)", () => {
    const { globals, remaining } = preprocessArgv(["change", "-d", "wip"]);
    assert.equal(globals.workingDir, undefined);
    assert.deepEqual(remaining, ["change", "-d", "wip"]);
  });

  it("leaves single-char short flags alone", () => {
    const { remaining } = preprocessArgv(["opened", "-a"]);
    assert.deepEqual(remaining, ["opened", "-a"]);
  });

  it("does NOT eat the token after -p (command-local)", () => {
    const { globals, remaining } = preprocessArgv(["opened", "-p", "-c", "1234.1"]);
    assert.equal(globals.port, undefined, "globals.port must not be set");
    assert.deepEqual(remaining, ["opened", "-p", "-c", "1234.1"]);
  });

  it("keeps bare -- end-of-options and stops flag inspection", () => {
    const { remaining } = preprocessArgv(["diff", "--", "--weird", "-summary"]);
    assert.deepEqual(remaining, ["diff", "--", "--weird", "-summary"]);
  });
});
