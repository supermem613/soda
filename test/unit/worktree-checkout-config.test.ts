import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY,
  CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT,
  CHECKOUT_WORKERS_CONFIG_KEY,
  CHECKOUT_WORKERS_DEFAULT,
} from "../../src/config/schema.js";
import { worktreeAddDetach, worktreeAddNoCheckout } from "../../src/git/ops.js";
import { setGitBackend, type GitBackend, type ProcResult, type ProcRunOpts } from "../../src/platform/proc.js";

class RecordingBackend implements GitBackend {
  public calls: Array<{ args: string[]; opts: ProcRunOpts }> = [];

  run(args: string[], opts: ProcRunOpts): ProcResult {
    this.calls.push({ args, opts });
    return { status: 0, stdout: Buffer.from(""), stderr: "" };
  }

  readHead(_repoRoot: string): { sha: string | null; ref: string | null } {
    return { sha: null, ref: null };
  }
}

describe("worktree checkout config", () => {
  it("injects parallel checkout config for full worktree add but not for no-checkout sparse creation", () => {
    const backend = new RecordingBackend();
    const cwd = "/tmp/repo";
    const dir = "/tmp/worktree";
    const ref = "HEAD";

    setGitBackend(backend);
    try {
      worktreeAddDetach(dir, ref, cwd);
      assert.equal(backend.calls.length, 1);
      assert.deepEqual(backend.calls[0].args, [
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

      backend.calls.length = 0;
      worktreeAddNoCheckout(dir, ref, cwd);
      assert.equal(backend.calls.length, 1);
      assert.deepEqual(backend.calls[0].args, ["worktree", "add", "--no-checkout", "--detach", dir, ref]);
      assert.equal(backend.calls[0].args.includes(`${CHECKOUT_WORKERS_CONFIG_KEY}=${CHECKOUT_WORKERS_DEFAULT}`), false);
      assert.equal(backend.calls[0].args.includes(`${CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY}=${CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT}`), false);
    } finally {
      setGitBackend(null);
    }
  });
});
