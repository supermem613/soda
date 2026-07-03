// sd status is the snapshot primitive the shell prompt (oh-my-posh) runs on
// every render, so it has two tenets: it does only local work, and it returns
// with very low latency. Latency is dominated by how much JavaScript Node must
// parse and evaluate before status can answer, so this guard pins the startup
// module graph: running `sd status` must not drag in the sibling worktree-route
// commands (diff / chunks / conflicts / opened) or the chunk + merge engines
// behind them. It measures the real thing — the modules a spawned `sd status`
// actually loads — via Node's built-in V8 coverage, which records every script
// the process compiles, including eagerly-imported-but-unused ones.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { cliPath, makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

const skipAll = process.env.SODA_TEST_PAL !== "production";

// Modules owned by the other worktree-route commands and the chunk/merge engines
// they pull in. None are part of the status snapshot, so none may load when the
// only command run is `sd status`.
const FORBIDDEN_ON_STATUS = [
  "dist/commands/diff.js",
  "dist/commands/chunks.js",
  "dist/commands/conflicts.js",
  "dist/commands/opened.js",
  "dist/commands/conflictView.js",
  "dist/chunks/materialize3.js",
  "dist/chunks/display.js",
  "dist/merge/conflictRegions.js",
  "dist/output/clDiff.js",
];

/** Collect the repo's own (`dist/`-relative) modules a coverage run compiled. */
function loadedDistModules(covDir: string): Set<string> {
  const loaded = new Set<string>();
  for (const file of fs.readdirSync(covDir)) {
    if (!file.endsWith(".json")) {
      continue;
    }
    const cov = JSON.parse(fs.readFileSync(path.join(covDir, file), "utf8")) as {
      result?: Array<{ url?: string }>;
    };
    for (const entry of cov.result ?? []) {
      const url = entry.url ?? "";
      if (!url.includes("/dist/")) {
        continue;
      }
      loaded.add(url.replace(/^file:\/\/\/?/, "").replace(/.*\/dist\//, "dist/"));
    }
  }
  return loaded;
}

describe("sd status startup module graph", { skip: skipAll }, () => {
  it("answers without loading the chunk / merge / diff engines", async () => {
    assert.ok(fs.existsSync(cliPath), "expected dist/cli.js to be available for production interop coverage");

    const root = mkTempDir("soda-status-startup-");
    const home = mkTempDir("soda-status-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });
    const covDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-status-cov-")));

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "repo init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
      assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

      const res = await runSd(["status"], repoDir, { ...env, NODE_V8_COVERAGE: covDir });
      assert.equal(res.status, 0, res.stderr || res.stdout);

      const payload = JSON.parse(res.stdout) as {
        command?: string;
        data?: { summary?: { stream?: string; streamIdentity?: string; attachedRef?: string | null } };
      };
      assert.equal(payload.command, "status");
      assert.equal(payload.data?.summary?.stream, "default");
      assert.equal(payload.data?.summary?.streamIdentity, "default");
      assert.equal(payload.data?.summary?.attachedRef, "main");

      const loaded = loadedDistModules(covDir);
      // Status actually executed: without this a broken run that loads nothing
      // would pass the absence checks below for the wrong reason.
      assert.ok(
        loaded.has("dist/commands/status.js"),
        "expected sd status to load commands/status.js",
      );

      const leaked = FORBIDDEN_ON_STATUS.filter((mod) => loaded.has(mod));
      assert.deepEqual(
        leaked,
        [],
        `sd status eagerly loaded non-status modules: ${leaked.join(", ")}`,
      );
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
      fs.rmSync(covDir, { recursive: true, force: true });
    }
  });
});
