import assert from "node:assert/strict";
import test from "node:test";

import { makeEnv, mkTempDir, runDescendantGitVersionProbe } from "../contracts/git/real-interop.js";

// Minimal child-git producer for runner descendant accounting. Keep this free of
// sd init and fixture builders so the accounting unit stays cheap.
test("child process git is observed on the descendant trace", async () => {
  const home = mkTempDir("soda-descendant-probe-home-");
  const result = await runDescendantGitVersionProbe(process.cwd(), makeEnv(home));
  assert.equal(result.status, 0, result.stderr || result.stdout);
});
