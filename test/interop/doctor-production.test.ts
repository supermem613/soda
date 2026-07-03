import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { cliPath, makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

const skipAll = process.env.SODA_TEST_PAL !== "production" || !fs.existsSync(cliPath);

describe("sd doctor production interop", { skip: skipAll }, () => {
  it("reports a healthy doctor result", async () => {
    const root = mkTempDir("soda-doctor-prod-");
    const home = mkTempDir("soda-doctor-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");

    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);

      const result = await runSd(["doctor"], repoDir, env);
      assert.equal(result.status, 0, `sd doctor failed: ${result.stderr || result.stdout}`);

      const payload = JSON.parse(result.stdout);
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "doctor");
      assert.equal(payload.schemaVersion, 2);
      assert.ok(Array.isArray(payload.data));
      assert.equal(typeof payload.timingMs, "number");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
