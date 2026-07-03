import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { cliPath, makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

const skipAll = process.env.SODA_TEST_PAL !== "production";

describe("update production smoke", { skip: skipAll }, () => {
  it("reports the self-update no-op result when this install is already current", async () => {
    assert.ok(fs.existsSync(cliPath), "expected dist/cli.js to be available for production interop coverage");

    const root = mkTempDir("soda-update-interop-");
    const home = mkTempDir("soda-update-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "repo init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
      assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

      const child = await runSd(["update"], repoDir, env);
      assert.equal(child.status, 0, child.stderr || child.stdout);
      const envelope = JSON.parse(child.stdout) as {
        ok: boolean;
        command: string;
        data?: {
          repoRoot?: string;
          alreadyUpToDate?: boolean;
          installed?: boolean;
          built?: boolean;
        };
      };
      assert.equal(envelope.ok, true);
      assert.equal(envelope.command, "update");
      assert.equal(typeof envelope.data?.repoRoot, "string");
      assert.equal(envelope.data?.alreadyUpToDate, true);
      assert.equal(envelope.data?.installed, false);
      assert.equal(envelope.data?.built, false);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
