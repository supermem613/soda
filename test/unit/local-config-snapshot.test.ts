import { describe, it, beforeEach, afterEach } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  localConfigValue,
  readEffectiveGitConfig,
  noteLocalConfigWrite,
  noteLocalConfigUnset,
  resetLocalConfigCache,
} from "../../src/git/configCache.js";
import { installRunnerGitBackend, testGitBackend } from "../support/testBackend.js";

function tmpRepo(seed: Record<string, string>): string {
  const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-config-snapshot-")));
  fs.mkdirSync(path.join(repo, ".git"), { recursive: true });
  const lines = ["[core]", "\trepositoryformatversion = 0", "\tbare = false"];
  for (const [key, value] of Object.entries(seed)) {
    const dot = key.lastIndexOf(".");
    const section = key.slice(0, dot);
    const name = key.slice(dot + 1);
    lines.push(`[${section}]`, `\t${name} = ${value}`);
  }
  fs.writeFileSync(path.join(repo, ".git", "config"), `${lines.join("\n")}\n`, "utf8");
  return repo;
}

function listCalls(calls: string[][]): string[][] {
  return calls.filter((args) => args[0] === "config" && args.includes("--list"));
}

describe("local config snapshot (per-process spawn economy)", () => {
  beforeEach(() => {
    resetLocalConfigCache();
  });
  afterEach(() => {
    resetLocalConfigCache();
  });

  it("serves remote.origin.url and core.hooksPath from on-disk .git/config without --list", () => {
    const repo = tmpRepo({
      "remote.origin.url": "https://example.com/repo.git",
      "core.hooksPath": "C:/repo/.sd/git-hooks",
    });
    try {
      testGitBackend.drainCalls();
      assert.equal(localConfigValue(repo, "remote.origin.url"), "https://example.com/repo.git");
      // core.hooksPath is read with mixed case here but git stores the key
      // lowercased; the cache must resolve it case-insensitively.
      assert.equal(localConfigValue(repo, "core.hooksPath"), "C:/repo/.sd/git-hooks");
      assert.equal(localConfigValue(repo, "remote.origin.url"), "https://example.com/repo.git");

      assert.equal(listCalls(testGitBackend.drainCalls()).length, 0);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });

  it("returns null for a key absent from the local config", () => {
    const repo = tmpRepo({ "remote.origin.url": "https://example.com/repo.git" });
    try {
      testGitBackend.drainCalls();
      assert.equal(localConfigValue(repo, "core.hooksPath"), null);
      assert.equal(listCalls(testGitBackend.drainCalls()).length, 0);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });

  it("reflects a written value without re-spawning git", () => {
    const repo = tmpRepo({ "remote.origin.url": "https://example.com/repo.git" });
    try {
      testGitBackend.drainCalls();
      // Prime the snapshot.
      assert.equal(localConfigValue(repo, "core.hooksPath"), null);
      noteLocalConfigWrite(repo, "core.hooksPath", "C:/repo/.sd/git-hooks");

      assert.equal(localConfigValue(repo, "core.hooksPath"), "C:/repo/.sd/git-hooks");
      noteLocalConfigUnset(repo, "core.hooksPath");
      assert.equal(localConfigValue(repo, "core.hooksPath"), null);

      assert.equal(listCalls(testGitBackend.drainCalls()).length, 0);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });

  it("keeps separate snapshots per repo root", () => {
    const repoA = tmpRepo({ "remote.origin.url": "https://example.com/a.git" });
    const repoB = tmpRepo({ "remote.origin.url": "https://example.com/b.git" });
    try {
      assert.equal(localConfigValue(repoA, "remote.origin.url"), "https://example.com/a.git");
      assert.equal(localConfigValue(repoB, "remote.origin.url"), "https://example.com/b.git");
    } finally {
      fs.rmSync(repoA, { recursive: true, force: true });
      fs.rmSync(repoB, { recursive: true, force: true });
    }
  });

  it("reads included configuration through git's effective config view", () => {
    const repo = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-effective-config-")));
    const included = path.join(repo, "included.config");
    try {
      installRunnerGitBackend("production");
      assert.equal(testGitBackend.run(["init", "-q"], { cwd: repo }).status, 0);
      fs.writeFileSync(included, "[remote \"archive\"]\n\turl = https://example.com/archive.git\n", "utf8");
      assert.equal(testGitBackend.run(["config", "--local", "include.path", included], { cwd: repo }).status, 0);

      const result = readEffectiveGitConfig(repo);
      assert.equal(result.ok, true);
      if (result.ok) {
        assert.equal(
          result.values.get("remote.archive.url"),
          "https://example.com/archive.git",
          JSON.stringify([...result.values]),
        );
      }
    } finally {
      installRunnerGitBackend("memory");
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });
});
