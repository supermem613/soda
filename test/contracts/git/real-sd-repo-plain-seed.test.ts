import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import path from "node:path";

import os from "node:os";

import {
  materializePlainBare,
  materializePlainUpstream,
  writeOriginRemote,
} from "./plain-seed.js";
import { RealSdRepo } from "../../support/realSdRepo.js";
import { runnerGitSpawnCount } from "../../support/testBackend.js";

const AUTOCRLF_PHANTOM_CONF = Buffer.from("a\r\nb\r\n", "utf8");

// Plain seed must materialize a usable committed repo with zero git spawns so
// lifecycle and interlock contracts can drop init/add/commit SETUP tax.
describe("RealSdRepo plain seed", () => {
  it("materializes README on main without spawning git", () => {
    const before = runnerGitSpawnCount();
    const r = new RealSdRepo({ seed: "plain" });
    try {
      const after = runnerGitSpawnCount();
      assert.equal(after, before, "plain seed must not spawn git during construct");
      assert.equal(nodeFs.readFileSync(path.join(r.cwd, "README.md"), "utf8"), "base\n");
      assert.ok(nodeFs.existsSync(path.join(r.cwd, ".git", "refs", "heads", "main")));
      const head = nodeFs.readFileSync(path.join(r.cwd, ".git", "HEAD"), "utf8").trim();
      assert.equal(head, "ref: refs/heads/main");
      const config = nodeFs.readFileSync(path.join(r.cwd, ".git", "config"), "utf8");
      assert.match(config, /maintenance[\s\S]*auto\s*=\s*false/);
      assert.match(config, /gc[\s\S]*auto\s*=\s*0/);
    } finally {
      r.destroy();
    }
  });

  it("materializes autocrlf phantom tip without spawning git", () => {
    const before = runnerGitSpawnCount();
    const r = new RealSdRepo({ seed: "autocrlf-phantom" });
    try {
      const after = runnerGitSpawnCount();
      assert.equal(after, before, "autocrlf-phantom seed must not spawn git during construct");
      const conf = nodeFs.readFileSync(path.join(r.cwd, "conf.txt"));
      assert.ok(conf.equals(AUTOCRLF_PHANTOM_CONF), "conf.txt must keep CRLF worktree bytes");
      const config = nodeFs.readFileSync(path.join(r.cwd, ".git", "config"), "utf8");
      assert.match(config, /autocrlf\s*=\s*true/);
      assert.equal(
        nodeFs.readFileSync(path.join(r.cwd, ".git", "HEAD"), "utf8").trim(),
        "ref: refs/heads/main",
      );
    } finally {
      r.destroy();
    }
  });

  
  it("materializes ftxt-autocrlf tip without spawning git", () => {
    const before = runnerGitSpawnCount();
    const r = new RealSdRepo({ seed: "ftxt-autocrlf" });
    try {
      const after = runnerGitSpawnCount();
      assert.equal(after, before, "ftxt-autocrlf seed must not spawn git during construct");
      const conf = nodeFs.readFileSync(path.join(r.cwd, "f.txt"));
      assert.ok(conf.equals(Buffer.from("1\r\n2\r\n3\r\n", "utf8")), "f.txt must keep CRLF worktree bytes");
      const config = nodeFs.readFileSync(path.join(r.cwd, ".git", "config"), "utf8");
      assert.match(config, /autocrlf\s*=\s*true/);
    } finally {
      r.destroy();
    }
  });

  it("materializes case-collision tip without spawning git", () => {
    const before = runnerGitSpawnCount();
    const r = new RealSdRepo({ seed: "case-collision" });
    try {
      const after = runnerGitSpawnCount();
      assert.equal(after, before, "case-collision seed must not spawn git during construct");
      assert.ok(nodeFs.existsSync(path.join(r.cwd, "dir", "README.md")));
      assert.equal(
        nodeFs.readFileSync(path.join(r.cwd, ".git", "HEAD"), "utf8").trim(),
        "ref: refs/heads/main",
      );
    } finally {
      r.destroy();
    }
  });

  it("materializes bare remote and upstream origin without spawning git", () => {
    const scratch = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-plain-remote-")));
    const before = runnerGitSpawnCount();
    const r = new RealSdRepo({ seed: "plain" });
    try {
      const remoteDir = path.join(scratch, "remote.git");
      const upstreamDir = path.join(scratch, "upstream");
      materializePlainBare(remoteDir);
      writeOriginRemote(r.cwd, remoteDir);
      materializePlainUpstream(upstreamDir, remoteDir);
      const after = runnerGitSpawnCount();
      assert.equal(after, before, "remote/upstream plain materialize must not spawn git");
      const localHead = nodeFs.readFileSync(path.join(r.cwd, ".git", "refs", "heads", "main"), "utf8").trim();
      const bareHead = nodeFs.readFileSync(path.join(remoteDir, "refs", "heads", "main"), "utf8").trim();
      const upHead = nodeFs.readFileSync(path.join(upstreamDir, ".git", "refs", "heads", "main"), "utf8").trim();
      assert.equal(bareHead, localHead);
      assert.equal(upHead, localHead);
      assert.match(nodeFs.readFileSync(path.join(r.cwd, ".git", "config"), "utf8"), /\[remote "origin"\]/);
      assert.match(nodeFs.readFileSync(path.join(remoteDir, "config"), "utf8"), /bare\s*=\s*true/);
    } finally {
      r.destroy();
      nodeFs.rmSync(scratch, { recursive: true, force: true });
    }
  });
});
