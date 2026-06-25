import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { classifyCliDispatch } from "../../src/cli/dispatch.js";

describe("cli dispatcher", () => {
  it("keeps removed prompt on the full CLI fallback for a shared error", () => {
    const dispatch = classifyCliDispatch(["-Z", "prompt"]);

    assert.equal(dispatch.kind, "main");
    assert.deepEqual(dispatch.globals, { verbose: true });
    assert.deepEqual(dispatch.remaining, ["prompt"]);
  });

  it("routes status through dependency-oriented command groups", () => {
    const dispatch = classifyCliDispatch(["status"]);

    assert.equal(dispatch.kind, "route");
    assert.equal(dispatch.route, "worktree");
    assert.deepEqual(dispatch.remaining, ["status"]);
  });

  it("keeps unknown commands on the full CLI fallback for shared errors and help", () => {
    const dispatch = classifyCliDispatch(["florp"]);

    assert.equal(dispatch.kind, "main");
    assert.deepEqual(dispatch.remaining, ["florp"]);
  });
});
