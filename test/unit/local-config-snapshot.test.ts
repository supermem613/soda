import { describe, it, beforeEach, afterEach } from "node:test";
import { strict as assert } from "node:assert";
import { setGitBackend, type GitBackend, type ProcResult, type ProcRunOpts } from "../../src/platform/proc.js";
import {
  localConfigValue,
  noteLocalConfigWrite,
  noteLocalConfigUnset,
  resetLocalConfigCache,
} from "../../src/git/configCache.js";

// A backend that serves `git config --list --local -z` from a seeded key set
// and records every git call. The snapshot cache must read local config with a
// single `--list` spawn and serve every subsequent key lookup from memory, so
// reading several keys for one repo may spawn git at most once.
function createListRecordingBackend(seed: Record<string, string>): { backend: GitBackend; calls: string[][] } {
  const calls: string[][] = [];
  const ok = (stdout: Buffer): ProcResult => ({ status: 0, stdout, stderr: "" });
  const backend: GitBackend = {
    run(args: string[], _opts: ProcRunOpts): ProcResult {
      calls.push([...args]);
      if (args[0] === "config" && args.includes("--list") && args.includes("--local")) {
        // git lowercases the variable name in --list output and separates
        // `key\nvalue` entries with NUL under -z.
        const body = Object.entries(seed)
          .map(([k, v]) => `${k.toLowerCase()}\n${v}\0`)
          .join("");
        return ok(Buffer.from(body, "utf8"));
      }
      return ok(Buffer.alloc(0));
    },
    readHead: () => ({ sha: null, ref: null }),
  };
  return { backend, calls };
}

function listCalls(calls: string[][]): string[][] {
  return calls.filter((args) => args[0] === "config" && args.includes("--list"));
}

describe("local config snapshot (per-process spawn economy)", () => {
  beforeEach(() => {
    resetLocalConfigCache();
  });
  afterEach(() => {
    setGitBackend(null);
    resetLocalConfigCache();
  });

  it("serves remote.origin.url and core.hooksPath from a single --list spawn", () => {
    const { backend, calls } = createListRecordingBackend({
      "remote.origin.url": "https://example.com/repo.git",
      "core.hooksPath": "C:/repo/.sd/git-hooks",
    });
    setGitBackend(backend);

    assert.equal(localConfigValue("/repo", "remote.origin.url"), "https://example.com/repo.git");
    // core.hooksPath is read with mixed case here but git stores the key
    // lowercased; the cache must resolve it case-insensitively.
    assert.equal(localConfigValue("/repo", "core.hooksPath"), "C:/repo/.sd/git-hooks");
    assert.equal(localConfigValue("/repo", "remote.origin.url"), "https://example.com/repo.git");

    assert.equal(listCalls(calls).length, 1);
  });

  it("returns null for a key absent from the local config", () => {
    const { backend, calls } = createListRecordingBackend({ "remote.origin.url": "https://example.com/repo.git" });
    setGitBackend(backend);

    assert.equal(localConfigValue("/repo", "core.hooksPath"), null);
    assert.equal(listCalls(calls).length, 1);
  });

  it("reflects a written value without re-spawning git", () => {
    const { backend, calls } = createListRecordingBackend({ "remote.origin.url": "https://example.com/repo.git" });
    setGitBackend(backend);

    // Prime the snapshot.
    assert.equal(localConfigValue("/repo", "core.hooksPath"), null);
    noteLocalConfigWrite("/repo", "core.hooksPath", "C:/repo/.sd/git-hooks");

    assert.equal(localConfigValue("/repo", "core.hooksPath"), "C:/repo/.sd/git-hooks");
    noteLocalConfigUnset("/repo", "core.hooksPath");
    assert.equal(localConfigValue("/repo", "core.hooksPath"), null);

    assert.equal(listCalls(calls).length, 1);
  });

  it("keeps separate snapshots per repo root", () => {
    const { backend } = createListRecordingBackend({ "remote.origin.url": "https://example.com/a.git" });
    setGitBackend(backend);

    assert.equal(localConfigValue("/repo-a", "remote.origin.url"), "https://example.com/a.git");
    assert.equal(localConfigValue("/repo-b", "remote.origin.url"), "https://example.com/a.git");
  });
});
