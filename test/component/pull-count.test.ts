import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";
import { TestRepo } from "./harness.js";

describe("sd pull incoming commit count", () => {
  for (const mode of ["default", "bound-default", "bound-stream", "rebase-stream", "default-merge", "stream-merge"]) {
    it(`counts incoming commits for ${mode}`, async () => {
      const repo = new TestRepo({ seed: [["local.txt", "base\n", "seed"]] });
      const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-pull-count-")));
      try {
        const remote = path.join(tmp, "remote.git");
        const up = path.join(tmp, "up");
        const git = (cwd: string, args: string[]) => {
          const result = repo.runGitIn(cwd, args);
          assert.equal(result.status, 0, result.stderr || result.stdout);
          return result.stdout.trim();
        };
        git(tmp, ["init", "--bare", "-b", "main", remote]);
        git(repo.cwd, ["remote", "add", "origin", remote]);
        git(repo.cwd, ["push", "-q", "origin", "main"]);
        fs.mkdirSync(up);
        git(up, ["init"]);
        git(up, ["remote", "add", "origin", remote]);
        git(up, ["fetch", "-q", "origin", "main"]);
        git(up, ["reset", "--hard", git(up, ["rev-parse", "FETCH_HEAD"])]);
        git(up, ["config", "user.email", "u@t"]);
        git(up, ["config", "user.name", "u"]);

        if (mode === "bound-default") {
          assert.equal((await repo.runSdRaw(["stream", "bind", "origin/main"])).status, 0);
        }
        if (mode.includes("stream")) {
          assert.equal((await repo.runSdRaw(["stream", "create", "feature"])).status, 0);
          if (mode !== "rebase-stream") {
            assert.equal((await repo.runSdRaw(["stream", "bind", "origin/main"])).status, 0);
          }
        }
        if (mode.endsWith("merge") || mode === "rebase-stream") {
          await repo.open("edit", ["local.txt"], { content: "local\n" });
          assert.equal((await repo.runSdRaw(["submit", "-d", "local edit"])).status, 0);
        }

        for (const content of ["first\n", "second\n"]) {
          fs.writeFileSync(path.join(up, "remote.txt"), content);
          git(up, ["add", "remote.txt"]);
          git(up, ["commit", "-qm", content.trim()]);
        }
        git(up, ["push", "-q", "origin", "main"]);

        const result = await repo.runSdRaw(["pull"]);
        assert.equal(result.status, 0, result.stderr || result.stdout);
        // SAFETY: successful pull output uses the JSON envelope with a result-record list.
        const { data } = JSON.parse(result.stdout) as { data: JsonObject[] };
        assert.equal(data[0]?.pulled, 2, "the fixture added two incoming commits");
      } finally {
        repo.destroy();
        fs.rmSync(tmp, { recursive: true, force: true });
      }
    });
  }
});
