import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("sd sidequest metadata CLI (matrix v5 short flags)", () => {
  it("sets, CAS-gates, unsets, and clears metadata with -p/-i/-u/-x", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      const start = await r.runSd(["sidequest", "start", "meta-cli", "-m", "run.host=seed"]);
      assert.equal(start.status, 0, start.stdout || start.stderr);

      const set = await r.runSd([
        "sidequest",
        "metadata",
        "meta-cli",
        "-p",
        "run.host=claude",
        "-i",
        "run.host=seed",
      ]);
      assert.equal(set.status, 0, set.stdout || set.stderr);
      const setPayload = /* SAFETY: asserted as { ok: boolean; data: Array<{ metadata?: Record<string, string> | null }> }. */ JSON.parse(set.stdout) as { ok: boolean; data: Array<{ metadata?: Record<string, string> | null }> };
      assert.equal(setPayload.ok, true);
      assert.equal(setPayload.data[0]?.metadata?.["run.host"], "claude");

      const casMiss = await r.runSd([
        "sidequest",
        "metadata",
        "meta-cli",
        "-p",
        "run.host=other",
        "-i",
        "run.host=stale",
      ]);
      assert.notEqual(casMiss.status, 0, "CAS miss must fail");
      const casPayload = /* SAFETY: asserted as { ok: boolean; error: string; hint?: string }. */ JSON.parse(casMiss.stdout) as { ok: boolean; error: string; hint?: string };
      assert.equal(casPayload.ok, false);
      assert.match(casPayload.error, /CAS failed|if-match|match/i);
      assert.match(casPayload.hint ?? "", /-i/);

      const unset = await r.runSd(["sidequest", "metadata", "meta-cli", "-u", "run.host"]);
      assert.equal(unset.status, 0, unset.stdout || unset.stderr);

      const clear = await r.runSd([
        "sidequest",
        "metadata",
        "meta-cli",
        "-p",
        "tmp=1",
      ]);
      assert.equal(clear.status, 0, clear.stdout || clear.stderr);
      const wipe = await r.runSd(["sidequest", "metadata", "meta-cli", "-x"]);
      assert.equal(wipe.status, 0, wipe.stdout || wipe.stderr);
      const wipePayload = /* SAFETY: asserted as { ok: boolean; data: Array<{ metadata?: Record<string, string> | null }> }. */ JSON.parse(wipe.stdout) as { ok: boolean; data: Array<{ metadata?: Record<string, string> | null }> };
      assert.equal(wipePayload.ok, true);
      assert.equal(wipePayload.data[0]?.metadata ?? null, null);

      const longFlag = await r.runSd(["sidequest", "metadata", "meta-cli", "--set", "k=v"]);
      assert.notEqual(longFlag.status, 0);
      const longPayload = /* SAFETY: asserted as { ok: boolean; error: string }. */ JSON.parse(longFlag.stdout) as { ok: boolean; error: string };
      assert.equal(longPayload.ok, false);
      assert.match(longPayload.error, /public flag --set is not allowed/);
    } finally {
      r.destroy();
    }
  });
});
