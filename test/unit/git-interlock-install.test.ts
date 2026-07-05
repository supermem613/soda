import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setGitBackend, type GitBackend, type ProcResult, type ProcRunOpts } from "../../src/platform/proc.js";
import { installGitInterlock } from "../../src/git/interlock.js";
import { resetLocalConfigCache } from "../../src/git/configCache.js";

// A stateful git backend that serves only the config calls the interlock
// install path issues. It stores the value written by
// `git config core.hooksPath <value>` and returns it on later
// `git config --list --local -z` reads, exactly like real git. The interlock
// now inspects core.hooksPath through the per-process local config snapshot, so
// reads arrive as a single `--list` spawn rather than a per-key `--get`.
// Every run is recorded so a test can assert the precise call sequence.
function createConfigRecordingBackend(): { backend: GitBackend; calls: string[][] } {
  const calls: string[][] = [];
  let storedHooksPath: string | null = null;
  const ok = (stdout: string): ProcResult => ({ status: 0, stdout: Buffer.from(stdout, "utf8"), stderr: "" });
  const backend: GitBackend = {
    run(args: string[], _opts: ProcRunOpts): ProcResult {
      calls.push([...args]);
      if (args[0] === "config" && args.includes("--list") && args.includes("--local")) {
        // git lowercases the variable name and separates `key\nvalue` entries
        // with NUL under -z.
        const body = storedHooksPath === null ? "" : `core.hookspath\n${storedHooksPath}\0`;
        return ok(body);
      }
      if (args[0] === "config" && args[1] === "core.hooksPath") {
        storedHooksPath = args[2];
        return ok("");
      }
      if (args[0] === "config" && args[1] === "--unset-all" && args[2] === "core.hooksPath") {
        storedHooksPath = null;
        return ok("");
      }
      return ok("");
    },
    readHead: () => ({ sha: null, ref: null }),
  };
  return { backend, calls };
}

function configCalls(calls: string[][]): string[][] {
  return calls.filter((args) => args[0] === "config");
}

describe("git interlock install (config spawn economy)", () => {
  it("issues exactly one core.hooksPath read and no write when the repo is already managed", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-interlock-install-"));
    const repo = path.join(dir, "repo");
    fs.mkdirSync(path.join(repo, ".git"), { recursive: true });

    const { backend, calls } = createConfigRecordingBackend();
    setGitBackend(backend);
    resetLocalConfigCache();
    try {
      // First install on a fresh repo writes the managed core.hooksPath.
      installGitInterlock(repo);

      // Simulate a fresh sd process: the per-process snapshot starts cold, so
      // the next install re-reads local config once.
      resetLocalConfigCache();

      // Now the repo is already managed. A second install must confirm the
      // managed hooksPath with a single local-config read and issue no
      // redundant write and no second read.
      calls.length = 0;
      installGitInterlock(repo);

      assert.deepEqual(configCalls(calls), [["config", "--list", "--local", "-z"]]);
    } finally {
      setGitBackend(null);
      resetLocalConfigCache();
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
