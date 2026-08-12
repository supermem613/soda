import { strict as assert } from "node:assert";
import { rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";

import { makeEnv, mkTempDir, runGit, runSd } from "../git/real-interop.js";

/**
 * Minimal production-PAL probe for runner descendant-git accounting.
 * Parent git spawns come from fixture git; child sd status produces descendant
 * git under SODA_TEST_DESCENDANT_GIT_TRACE. Keep this file free of detached
 * servers so nested runner checks stay cheap.
 */
test("child sd git is visible to descendant accounting", async () => {
  const home = mkTempDir("soda-descendant-probe-home-");
  const cwd = mkTempDir("soda-descendant-probe-cwd-");
  const env = makeEnv(home);
  try {
    assert.equal((await runGit(["init"], cwd, env)).status, 0);
    assert.equal((await runGit(["config", "user.email", "probe@example.invalid"], cwd, env)).status, 0);
    assert.equal((await runGit(["config", "user.name", "Probe"], cwd, env)).status, 0);
    writeFileSync(path.join(cwd, "a.txt"), "a\n");
    assert.equal((await runGit(["add", "a.txt"], cwd, env)).status, 0);
    assert.equal((await runGit(["commit", "-qm", "seed"], cwd, env)).status, 0);

    const status = await runSd(["status"], cwd, env);
    assert.equal(status.status, 0, status.stderr || status.stdout);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
  }
});
