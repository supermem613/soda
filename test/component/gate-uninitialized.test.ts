import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

function assertGated(out: { status: number; stdout: string; stderr: string }, command: string): void {
  assert.notEqual(out.status, 0, `${command} should have exited non-zero on an uninitialized repo`);
  const js = /* SAFETY: asserted as { ok?: boolean; error?: string; hint?: string }. */ JSON.parse(out.stdout) as { ok?: boolean; error?: string; hint?: string };
  assert.equal(js.ok, false, `${command} should return an error envelope: ${out.stdout}`);
  const text = `${js.error ?? ""} ${js.hint ?? ""}`;
  assert.ok(/sd init/.test(text), `${command} error should tell the user to run \`sd init\`: ${out.stdout}`);
}

describe("initialization gate / uninitialized repo", () => {
  it("fails a read command loudly and creates no .sd", async () => {
    const repo = new TestRepo({ autoInit: false });
    try {
      const sdDir = path.join(repo.cwd, ".sd");
      assert.ok(!fs.existsSync(sdDir), "precondition: repo starts without .sd");

      const out = await repo.runSd(["opened"]);
      assertGated(out, "opened");
      assert.ok(!fs.existsSync(sdDir), "a gated read command must not create .sd");
    } finally {
      repo.destroy();
    }
  });

  it("fails a mutating command loudly and creates no .sd", async () => {
    const repo = new TestRepo({ autoInit: false });
    try {
      const sdDir = path.join(repo.cwd, ".sd");
      assert.ok(!fs.existsSync(sdDir), "precondition: repo starts without .sd");

      const out = await repo.runSd(["pull"]);
      assertGated(out, "pull");
      assert.ok(!fs.existsSync(sdDir), "a gated mutating command must not create .sd");
    } finally {
      repo.destroy();
    }
  });

  it("sd init clears the gate for subsequent commands", async () => {
    const repo = new TestRepo({ autoInit: false });
    try {
      const gated = await repo.runSd(["opened"]);
      assertGated(gated, "opened");

      const initOut = await repo.runSd(["init"]);
      assert.equal(initOut.status, 0, `sd init failed: ${initOut.stderr || initOut.stdout}`);

      const afterInit = await repo.runSd(["opened"]);
      assert.equal(afterInit.status, 0, `opened should succeed after init: ${afterInit.stderr || afterInit.stdout}`);
      const js = /* SAFETY: asserted as { ok?: boolean }. */ JSON.parse(afterInit.stdout) as { ok?: boolean };
      assert.equal(js.ok, true, `opened should succeed after init: ${afterInit.stdout}`);
    } finally {
      repo.destroy();
    }
  });
});
