import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import path from "node:path";

import { removeTempDir } from "../../support/temp.js";
import { makeEnv, mkTempDir, runSd } from "./real-interop.js";

// Real-git contract: `sd init` must produce one repo layout regardless of what
// the target directory already holds. The git dir belongs inside the repo, so
// `repoWorkspaceDir` (which derives `.sd` from the common git dir's parent)
// resolves to `<repo>/.sd`. A layout that parks the git dir beside the repo
// pushes `.sd` a level above the repo, which on Windows lands under an
// unwritable root such as `C:\Users`.
describe("sd init on a directory that already has files", () => {
  it("keeps the git dir inside the repo and creates the workspace at <repo>/.sd", async () => {
    const home = mkTempDir("soda-init-nonempty-home-");
    const parent = mkTempDir("soda-init-nonempty-");
    const repo = path.join(parent, "project");
    nodeFs.mkdirSync(repo, { recursive: true });
    nodeFs.writeFileSync(path.join(repo, "README.md"), "seed\n");

    try {
      const out = await runSd(["init"], repo, makeEnv(home));
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const envelope = /* SAFETY: asserted as { ok?: boolean; command?: string }. */ JSON.parse(out.stdout) as { ok?: boolean; command?: string };
      assert.equal(envelope.ok, true, `sd init returned an error envelope: ${out.stdout}`);
      assert.equal(envelope.command, "init");

      const dotGit = path.join(repo, ".git");
      assert.ok(nodeFs.existsSync(dotGit), `expected ${dotGit} to exist`);
      const dotGitStat = nodeFs.statSync(dotGit);
      const found = dotGitStat.isDirectory()
        ? "a directory"
        : `a file pointing at ${nodeFs.readFileSync(dotGit, "utf8").trim()}`;
      assert.ok(
        dotGitStat.isDirectory(),
        `expected ${dotGit} to be the git directory itself, found ${found}`,
      );

      for (const artifact of ["repo-id", "meta.json"]) {
        const p = path.join(repo, ".sd", artifact);
        assert.ok(nodeFs.existsSync(p), `expected ${p} to exist`);
      }

      assert.equal(nodeFs.readFileSync(path.join(repo, "README.md"), "utf8"), "seed\n");
    } finally {
      removeTempDir(parent);
      removeTempDir(home);
    }
  });
});
