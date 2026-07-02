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
import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable() || "requires fresh-process V8 coverage; default tests are subprocess-free";

// Modules owned by the other worktree-route commands and the chunk/merge engines
// they pull in. None are part of the status snapshot, so none may load when the
// only command run is `sd status`.
const FORBIDDEN_ON_STATUS = [
  "dist/commands/diff.js",
  "dist/commands/chunks.js",
  "dist/commands/conflicts.js",
  "dist/commands/opened.js",
  "dist/commands/conflictView.js",
  "dist/chunks/ownership.js",
  "dist/chunks/reconstruct.js",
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

describe("sd status startup module graph", () => {
  it("answers without loading the chunk / merge / diff engines", { skip: skipAll }, async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    const covDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-status-cov-")));
    try {
      const res = await repo.runSd(["status"], { extraEnv: { NODE_V8_COVERAGE: covDir } });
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
      repo.destroy();
      fs.rmSync(covDir, { recursive: true, force: true });
    }
  });
});
