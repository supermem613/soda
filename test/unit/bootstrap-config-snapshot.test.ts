import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { ConfigResolver } from "../../src/config/resolver.js";
import { testGitBackend } from "../support/testBackend.js";

function tmpRepo(): string {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-bootstrap-config-")));
  fs.mkdirSync(path.join(repo, ".git"), { recursive: true });
  const lines = [
    "[core]",
    "\trepositoryformatversion = 0",
    "\tbare = false",
    "[user]",
    "\tname = Fixture User",
    "\temail = fixture@example.com",
  ];
  fs.writeFileSync(path.join(repo, ".git", "config"), `${lines.join("\n")}\n`, "utf8");
  return repo;
}

function configReads(calls: string[][], flag: string): string[][] {
  return calls.filter((args) => args[0] === "config" && args.includes(flag));
}

describe("git config bootstrap snapshot (per-process spawn economy)", () => {
  it("resolves every git-bootstrapped key from one config --list spawn with no per-key --get", () => {
    const repo = tmpRepo();
    const profileRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-bootstrap-profile-")));
    try {
      const resolver = new ConfigResolver({ repoRoot: repo, profileRoot });
      testGitBackend.drainCalls();

      // Three git-bootstrapped lookups in one process. user.name and user.email
      // map to git keys; journal.undo.maxEntries is soda-internal and never in
      // git, so today it still wastes a third per-key spawn resolving to
      // not-found. All three must be served by a single cross-scope snapshot.
      resolver.resolve("user.name");
      resolver.resolve("user.email");
      resolver.resolve("journal.undo.maxEntries");

      const calls = testGitBackend.drainCalls();
      // Per-key reads use `config --show-origin --get <key>` (one cold spawn
      // each). After the snapshot lands there must be zero per-key --get reads
      // and exactly one `config --list` snapshot spawn.
      assert.equal(configReads(calls, "--get").length, 0);
      assert.equal(configReads(calls, "--list").length, 1);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
      fs.rmSync(profileRoot, { recursive: true, force: true });
    }
  });
});
