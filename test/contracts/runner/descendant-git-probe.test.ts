import { strict as assert } from "node:assert";
import { rmSync } from "node:fs";
import { test } from "node:test";

import { materializePlainSeed } from "../git/plain-seed.js";
import { makeEnv, mkTempDir, runSd } from "../git/real-interop.js";

/**
 * Minimal production-PAL probe for runner descendant-git accounting.
 * Parent fixture is zero-git plain seed; child sd status produces descendant
 * git under SODA_TEST_DESCENDANT_GIT_TRACE when the runner enables it. Keep this
 * file free of detached servers so nested runner checks stay cheap.
 */
test("child sd git is visible to descendant accounting", async () => {
  const home = mkTempDir("soda-descendant-probe-home-");
  const cwd = mkTempDir("soda-descendant-probe-cwd-");
  const env = makeEnv(home);
  try {
    // SETUP: FS plain tip — no init/config/add/commit parent spawns.
    materializePlainSeed(cwd);

    const status = await runSd(["status"], cwd, env);
    assert.equal(status.status, 0, status.stderr || status.stdout);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
    rmSync(home, { recursive: true, force: true });
  }
});
