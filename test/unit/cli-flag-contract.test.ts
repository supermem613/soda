import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { preprocessArgv } from "../../src/grammar/preprocess.js";
import { SodaError } from "../../src/errors.js";

/**
 * Frozen matrix v5 contracts for the public argv surface, plus the unique
 * preprocess edges formerly duplicated in preprocess.test.ts.
 * Source of truth: session flag-matrix-proposal.md (FROZEN).
 */
describe("cli flag contract v5 (preprocess)", () => {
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

  it("rejects public --perf (no double-dash public names)", () => {
    assert.throws(
      () => preprocessArgv(["--perf", "status"]),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /--perf/);
        return true;
      },
    );
  });

  it("rejects public --name tokens", () => {
    assert.throws(
      () => preprocessArgv(["status", "--summary"]),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /--summary/);
        return true;
      },
    );
  });

  it("rejects public --name tokens with EFLAG", () => {
    assert.throws(
      () => preprocessArgv(["--text", "status"]),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /--text/);
        return true;
      },
    );
  });

  it("rejects multi-character single-dash flags (single-letter only)", () => {
    assert.throws(
      () => preprocessArgv(["status", "-summary"]),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /-summary/);
        return true;
      },
    );
  });

  it("rejects multi-character single-dash flags with EFLAG", () => {
    assert.throws(
      () => preprocessArgv(["-ztag", "opened"]),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /-ztag/);
        return true;
      },
    );
  });

  it("keeps bare -- end-of-options and stops flag inspection", () => {
    const { remaining } = preprocessArgv(["diff", "--", "--weird", "-summary"]);
    assert.deepEqual(remaining, ["diff", "--", "--weird", "-summary"]);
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

  it("leaves single-letter command flags untouched", () => {
    const { remaining } = preprocessArgv(["opened", "-a", "-c", "default"]);
    assert.deepEqual(remaining, ["opened", "-a", "-c", "default"]);
  });

  it("still accepts -Z verbose", () => {
    const { globals, remaining } = preprocessArgv(["-Z", "status"]);
    assert.equal(globals.verbose, true);
    assert.deepEqual(remaining, ["status"]);
  });

  it("does NOT strip -d (command-local text family)", () => {
    const { globals, remaining } = preprocessArgv(["change", "-d", "wip"]);
    assert.equal(globals.workingDir, undefined);
    assert.deepEqual(remaining, ["change", "-d", "wip"]);
  });

  it("does NOT eat the token after -p (command-local)", () => {
    const { globals, remaining } = preprocessArgv(["opened", "-p", "-c", "1234.1"]);
    assert.equal(globals.port, undefined, "globals.port must not be set");
    assert.deepEqual(remaining, ["opened", "-p", "-c", "1234.1"]);
  });

  it("passes internal worker markers starting with --__", () => {
    const { remaining } = preprocessArgv(["vdiff", "--__vdiff-worker", "--__vdiff-history"]);
    assert.deepEqual(remaining, ["vdiff", "--__vdiff-worker", "--__vdiff-history"]);
  });

  it("leaves sidequest -z for sparse paths (does not enable perf)", () => {
    const { globals, remaining } = preprocessArgv(["sidequest", "start", "x", "-z", "src"]);
    assert.equal(globals.perfEnabled, undefined);
    assert.deepEqual(remaining, ["sidequest", "start", "x", "-z", "src"]);
  });
});
