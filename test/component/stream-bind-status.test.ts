// Status shows three identities: attached Git branch, soda remote bind, Git @{u}.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import os from "node:os";
import { TestRepo } from "./harness.js";

const LOCAL_BRANCH = "topic";
const BIND_REMOTE = "origin";
const BIND_BRANCH = "main";

interface StatusSummary {
  branch?: string | null;
  remote?: string;
  remoteBranch?: string;
  upstream?: string;
}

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

function envelope(stdout: string): { ok?: boolean; data?: { summary?: StatusSummary } } {
  return /* SAFETY: asserted as a soda status envelope. Tests read data.summary identities. */ JSON.parse(stdout) as { ok?: boolean; data?: { summary?: StatusSummary } };
}

describe("default stream status identities", () => {
  it("sd status shows attached branch, soda bind, and Git upstream as three fields", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      attachLocalBranch(r, LOCAL_BRANCH);
      assert.equal((await r.runSdRaw(["stream", "bind", `${BIND_REMOTE}/${BIND_BRANCH}`])).status, 0);
      assert.equal(r.runGit(["config", `branch.${LOCAL_BRANCH}.remote`, BIND_REMOTE]).status, 0);
      assert.equal(r.runGit(["config", `branch.${LOCAL_BRANCH}.merge`, `refs/heads/${LOCAL_BRANCH}`]).status, 0);

      const res = await r.runSdRaw(["status"]);
      assert.equal(res.status, 0, `status failed: ${res.stdout}${res.stderr}`);
      const summary = envelope(res.stdout).data?.summary;
      assert.equal(summary?.branch, LOCAL_BRANCH, "branch is the attached Git branch");
      assert.equal(summary?.remote, BIND_REMOTE, "remote is the soda bind remote");
      assert.equal(summary?.remoteBranch, BIND_BRANCH, "remoteBranch is the soda bind branch");
      assert.ok(summary?.upstream, "upstream is Git @{u}");
      assert.notEqual(summary?.upstream, `${BIND_REMOTE}/${BIND_BRANCH}`, "upstream is Git @{u}, not the soda bind");
    } finally {
      r.destroy();
    }
  });
});
