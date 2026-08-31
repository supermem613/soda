// Default-stream transfer stays branchless. Bind is the writer; push/pull/sync consume it.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import os from "node:os";
import { TestRepo } from "./harness.js";

const LOCAL_BRANCH = "topic";
const BIND_REMOTE = "origin";
const BIND_BRANCH = "main";

function withOrigin(r: TestRepo): void {
  const remote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-remote-"))) + path.sep + "remote.git";
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
  assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
  const push = r.runGit(["push", "-q", "origin", "main"]);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);
}

function attachLocalBranch(r: TestRepo, name: string): void {
  const head = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
  assert.equal(r.runGit(["update-ref", `refs/heads/${name}`, head]).status, 0, `update-ref ${name} failed`);
  const checkout = r.runGit(["checkout", "-q", name]);
  assert.equal(checkout.status, 0, `checkout ${name} failed: ${checkout.stderr}`);
}

function envelope(stdout: string): { ok?: boolean; error?: string; hint?: string; data?: Array<{ branch?: string; upstream?: string }> } {
  return /* SAFETY: asserted as a soda JSON envelope. Tests read ok, hint, and data branch fields. */ JSON.parse(stdout) as { ok?: boolean; error?: string; hint?: string; data?: Array<{ branch?: string; upstream?: string }> };
}

describe("default stream branchless transfer", () => {
  it("sd push -n on default uses the soda bind, not the attached branch name", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      attachLocalBranch(r, LOCAL_BRANCH);
      assert.equal((await r.runSdRaw(["stream", "bind", `${BIND_REMOTE}/${BIND_BRANCH}`])).status, 0);

      const res = await r.runSdRaw(["push", "-n"]);
      assert.equal(res.status, 0, `push -n failed: ${res.stdout}${res.stderr}`);
      const payload = envelope(res.stdout);
      assert.equal(payload.ok, true);
      const record = payload.data?.[0];
      assert.equal(record?.branch, BIND_BRANCH, "preview publishes the bound remote branch");
      assert.equal(record?.upstream, `${BIND_REMOTE}/${BIND_BRANCH}`);
    } finally {
      r.destroy();
    }
  });

  it("sd push <branch> on default points at stream bind", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      const res = await r.runSdRaw(["push", "main"]);
      assert.notEqual(res.status, 0);
      const payload = envelope(res.stdout);
      assert.match(payload.error ?? "", /default stream/);
      assert.match(payload.hint ?? "", /sd stream bind/);
    } finally {
      r.destroy();
    }
  });

  it("sd pull <branch> on default points at stream bind", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      const res = await r.runSdRaw(["pull", "main"]);
      assert.notEqual(res.status, 0);
      const payload = envelope(res.stdout);
      assert.match(payload.error ?? "", /default stream/);
      assert.match(payload.hint ?? "", /sd stream bind/);
    } finally {
      r.destroy();
    }
  });
});
