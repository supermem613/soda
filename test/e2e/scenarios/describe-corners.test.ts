import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function json(res: { stdout: string }): { ok: boolean; command: string; data: Array<Record<string, unknown>>; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

describe("sd describe", () => {
  it("renders a commit summary and patch body for an existing changelist", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      r.writeFile("a.txt", "changed\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "tweak a"]);
      const sha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const out = await r.runSd(["describe", sha]);
      assert.equal(out.status, 0, out.stderr);
      const parsed = json(out);
      assert.equal(parsed.data.length, 1);
      const row = parsed.data[0] as { cl?: string; commit?: string; body?: string };
      assert.equal(row.cl, sha);
      assert.equal(row.commit, sha);
      assert.match(String(row.body ?? ""), /tweak a/);
      assert.match(String(row.body ?? ""), /a\.txt/);
    } finally {
      r.destroy();
    }
  });

  it("reports unknown changelists as an error record", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const out = await r.runSd(["describe", "deadbeef"]);
      assert.equal(out.status, 0, out.stderr);
      const parsed = json(out);
      assert.equal(parsed.data.length, 1);
      const row = parsed.data[0] as { error?: string };
      assert.match(String(row.error ?? ""), /unknown changelist/i);
    } finally {
      r.destroy();
    }
  });
});
