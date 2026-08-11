import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { preprocessArgv } from "../../src/grammar/preprocess.js";
import { SodaError } from "../../src/errors.js";

/**
 * Frozen matrix v5 contracts for the public argv surface.
 * Source of truth: session flag-matrix-proposal.md (FROZEN).
 */
describe("cli flag contract v5 (preprocess)", () => {
  it("enables perf via -z", () => {
    const { globals, remaining } = preprocessArgv(["-z", "status"]);
    assert.equal(globals.perfEnabled, true);
    assert.deepEqual(remaining, ["status"]);
  });

  it("rejects public --perf (no double-dash public names)", () => {
    assert.throws(
      () => preprocessArgv(["--perf", "status"]),
      (err: unknown) => {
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
      (err: unknown) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /--summary/);
        return true;
      },
    );
  });

  it("rejects multi-character single-dash flags (single-letter only)", () => {
    assert.throws(
      () => preprocessArgv(["status", "-summary"]),
      (err: unknown) => {
        assert.ok(err instanceof SodaError);
        assert.equal(err.code, "EFLAG");
        assert.match(err.sdMessage, /-summary/);
        return true;
      },
    );
  });

  it("keeps bare -- end-of-options", () => {
    const { remaining } = preprocessArgv(["diff", "--", "--weird"]);
    assert.deepEqual(remaining, ["diff", "--", "--weird"]);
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
