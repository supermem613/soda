import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY,
  CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT,
  CHECKOUT_WORKERS_CONFIG_KEY,
  CHECKOUT_WORKERS_DEFAULT,
} from "../../src/config/schema.js";
import { worktreeAddDetachArgs, worktreeAddNoCheckoutArgs } from "../../src/git/ops.js";

describe("worktree checkout config", () => {
  it("injects parallel checkout config for full worktree add but not for no-checkout sparse creation", () => {
    const dir = "/tmp/worktree";
    const ref = "HEAD";

    assert.deepEqual(worktreeAddDetachArgs(dir, ref), [
      "-c",
      `${CHECKOUT_WORKERS_CONFIG_KEY}=${CHECKOUT_WORKERS_DEFAULT}`,
      "-c",
      `${CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY}=${CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT}`,
      "worktree",
      "add",
      "--detach",
      dir,
      ref,
    ]);

    const noCheckoutArgs = worktreeAddNoCheckoutArgs(dir, ref);
    assert.deepEqual(noCheckoutArgs, ["worktree", "add", "--no-checkout", "--detach", dir, ref]);
    assert.equal(noCheckoutArgs.includes(`${CHECKOUT_WORKERS_CONFIG_KEY}=${CHECKOUT_WORKERS_DEFAULT}`), false);
    assert.equal(noCheckoutArgs.includes(`${CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY}=${CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT}`), false);
  });
});
