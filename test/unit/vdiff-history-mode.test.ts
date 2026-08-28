import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { resolveVdiffEllipsisAlias, resolveVdiffHistoryDepth, assertHistoryDepthAliasOnly } from "../../src/commands/vdiff.js";
import { SodaError } from "../../src/errors.js";

describe("sd vdiff ... alias resolution", () => {
  it("resolves the ... token to the working-tree alias", () => {
    assert.equal(resolveVdiffEllipsisAlias("...", {}), true);
  });

  it("leaves ordinary targets off the alias", () => {
    assert.equal(resolveVdiffEllipsisAlias(undefined, {}), false);
    assert.equal(resolveVdiffEllipsisAlias("main", {}), false);
    assert.equal(resolveVdiffEllipsisAlias(".", {}), false);
  });

  it("resolves the history-pane depth from -m regardless of the token", () => {
    // resolveVdiffHistoryDepth only parses -m. The ... alias governs whether the
    // pane is shown; this helper just bounds its depth when it is.
    assert.equal(resolveVdiffHistoryDepth({}), 25);
    assert.equal(resolveVdiffHistoryDepth({ m: "50" }), 50);
    assert.equal(resolveVdiffHistoryDepth({ m: "0" }), 25);
    assert.equal(resolveVdiffHistoryDepth({ m: "not-a-number" }), 25);
  });

  it("rejects -m without the ... alias so the flag never silently no-ops", () => {
    assert.throws(
      () => assertHistoryDepthAliasOnly(false, { m: "50" }),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError, "expected a SodaError for the -m guard");
        assert.match(String((/* SAFETY: asserted as SodaError. */ err as SodaError).message), /sd vdiff \.\.\./);
        return true;
      },
    );
  });

  it("allows -m with the ... alias and allows the alias without -m", () => {
    assert.doesNotThrow(() => assertHistoryDepthAliasOnly(true, { m: "50" }));
    assert.doesNotThrow(() => assertHistoryDepthAliasOnly(true, {}));
    assert.doesNotThrow(() => assertHistoryDepthAliasOnly(false, {}));
  });

  it("rejects -o combined with the ... alias with a clear live-serve error", () => {
    assert.throws(
      () => resolveVdiffEllipsisAlias("...", { html: "out.html" }),
      <TUnparsed>(err: TUnparsed) => {
        assert.ok(err instanceof SodaError, "expected a SodaError for the -o guard");
        assert.match(String((/* SAFETY: asserted as SodaError. */ err as SodaError).message), /-o/);
        return true;
      },
    );
  });
});
