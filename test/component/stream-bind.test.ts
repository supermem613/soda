// Default-stream remote bind is a soda policy, not a Git-upstream rewrite.
// Local attached branch, persisted remote+branch, and Git @{u} stay three identities.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import os from "node:os";
import { TestRepo } from "./harness.js";

const LOCAL_BRANCH = "topic";
const BIND_REMOTE = "origin";
const BIND_BRANCH = "main";
const NESTED_BIND_BRANCH = "user/marcusm/foo";

interface StreamFile {
  defaultBranch?: string;
  streams: Record<string, {
    remote?: string;
    remoteBranch?: string;
  }>;
}

function withOrigin(r: TestRepo): string {
  const remote = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-remote-"))) + path.sep + "remote.git";
  fs.mkdirSync(remote, { recursive: true });
  fs.writeFileSync(path.join(remote, "HEAD"), "ref: refs/heads/main\n");
  assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0, "remote add failed");
  const push = r.runGit(["push", "-q", "origin", "main"]);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);
  return remote;
}

function streamsPath(r: TestRepo): string {
  return path.join(r.workspaceRepoDir(), "streams.json");
}

function readStreams(r: TestRepo): StreamFile {
  return /* SAFETY: asserted as StreamFile. This file is soda streams.json from the test repo. */ JSON.parse(fs.readFileSync(streamsPath(r), "utf8")) as StreamFile;
}

function attachLocalBranch(r: TestRepo, name: string): void {
  const head = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
  assert.equal(r.runGit(["update-ref", `refs/heads/${name}`, head]).status, 0, `update-ref ${name} failed`);
  const checkout = r.runGit(["checkout", "-q", name]);
  assert.equal(checkout.status, 0, `checkout ${name} failed: ${checkout.stderr}`);
}

function attachedBranch(r: TestRepo): string {
  return r.runGit(["rev-parse", "--abbrev-ref", "HEAD"]).stdout.trim();
}

function gitUpstream(r: TestRepo): string {
  const result = r.runGit(["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]);
  return result.status === 0 ? result.stdout.trim() : "";
}

function envelope(stdout: string): { ok?: boolean; command?: string; error?: string; hint?: string; data?: unknown } {
  return /* SAFETY: asserted as a soda JSON envelope. Tests read ok, error, and hint fields. */ JSON.parse(stdout) as { ok?: boolean; command?: string; error?: string; hint?: string; data?: unknown };
}

describe("default stream remote bind", () => {
  it("sd stream bind origin/main persists soda bind and keeps the attached local branch", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      attachLocalBranch(r, LOCAL_BRANCH);
      assert.equal(attachedBranch(r), LOCAL_BRANCH);
      const upstreamBefore = gitUpstream(r);

      const res = await r.runSdRaw(["stream", "bind", `${BIND_REMOTE}/${BIND_BRANCH}`]);
      assert.equal(res.status, 0, `bind failed: ${res.stdout}${res.stderr}`);
      const payload = envelope(res.stdout);
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "stream");

      const binding = readStreams(r).streams.default;
      assert.equal(binding?.remote, BIND_REMOTE, "bind writes streams.default.remote");
      assert.equal(binding?.remoteBranch, BIND_BRANCH, "bind writes streams.default.remoteBranch");
      assert.equal(attachedBranch(r), LOCAL_BRANCH, "bind must not switch the attached Git branch");
      assert.equal(gitUpstream(r), upstreamBefore, "bind must not write Git upstream");
    } finally {
      r.destroy();
    }
  });

  it("sd stream bind origin/user/marcusm/foo splits on the first slash", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      const res = await r.runSdRaw(["stream", "bind", `${BIND_REMOTE}/${NESTED_BIND_BRANCH}`]);
      assert.equal(res.status, 0, `nested bind failed: ${res.stdout}${res.stderr}`);
      const binding = readStreams(r).streams.default;
      assert.equal(binding?.remote, BIND_REMOTE);
      assert.equal(binding?.remoteBranch, NESTED_BIND_BRANCH);
    } finally {
      r.destroy();
    }
  });

  it("sd stream unbind on default restores and reattaches the repository default branch", async () => {
    const r = new TestRepo({ autoInit: false, seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      const remoteHead = path.join(r.cwd, ".git", "refs", "remotes", "origin", "HEAD");
      fs.mkdirSync(path.dirname(remoteHead), { recursive: true });
      fs.writeFileSync(remoteHead, "ref: refs/remotes/origin/main\n");
      assert.equal((await r.runSdRaw(["init"])).status, 0);
      attachLocalBranch(r, LOCAL_BRANCH);
      assert.equal(r.runGit(["config", "init.defaultBranch", "master"]).status, 0);
      assert.equal((await r.runSdRaw(["stream", "bind", `${BIND_REMOTE}/${NESTED_BIND_BRANCH}`])).status, 0);

      const res = await r.runSdRaw(["stream", "unbind"]);
      assert.equal(res.status, 0, `unbind failed: ${res.stdout}${res.stderr}`);
      const payload = envelope(res.stdout);
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "stream");

      const binding = readStreams(r).streams.default;
      assert.equal(binding?.remote, BIND_REMOTE);
      assert.equal(binding?.remoteBranch, BIND_BRANCH);
      assert.equal(attachedBranch(r), BIND_BRANCH);
    } finally {
      r.destroy();
    }
  });

  it("sd stream unbind on default refuses when init.defaultBranch is missing", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      withOrigin(r);
      attachLocalBranch(r, LOCAL_BRANCH);
      assert.equal((await r.runSdRaw(["stream", "bind", `${BIND_REMOTE}/${NESTED_BIND_BRANCH}`])).status, 0);

      const res = await r.runSdRaw(["stream", "unbind"]);
      assert.notEqual(res.status, 0);
      const payload = envelope(res.stdout);
      assert.equal(payload.ok, false);
      assert.match(payload.error ?? "", /init\.defaultBranch/);
      assert.match(payload.hint ?? "", /sd stream bind/);

      const binding = readStreams(r).streams.default;
      assert.equal(binding?.remoteBranch, NESTED_BIND_BRANCH);
    } finally {
      r.destroy();
    }
  });
});
