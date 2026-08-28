import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";

import { TestRepo } from "./harness.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-overlap-")));
}

describe("sd sidequest finish blocks on a dirty overlapping origin path", () => {
  it("finish still blocks on OVERLAPPING dirty origin file", async () => {
    const dirtyBytes = Buffer.from([0x00, 0x01, 0x02, 0x03, 0x0a]);
    const cases = [
      {
        name: "same-path unstaged",
        sidequestPath: "b.txt",
        dirtyPath: "b.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
      },
      {
        name: "same-path staged",
        sidequestPath: "b.txt",
        dirtyPath: "b.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
          repo.runGit(["add", dirtyPath]);
        },
      },
      {
        name: "directory-prefix ancestor/descendant collision",
        sidequestPath: "nested/file.txt",
        dirtyPath: "nested/child.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.mkdirSync(path.dirname(path.join(repo.cwd, dirtyPath)), { recursive: true });
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
      },
      {
        name: "canonical case/NFC alias",
        sidequestPath: "b.txt",
        dirtyPath: "B.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
      },
    ] as const;

    for (const scenario of cases) {
      const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"], ["b.txt", "base\n", "c1"]] });
      const root = mkRoot();
      try {
        const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
        assert.equal(start.status, 0, `start failed for ${scenario.name}: ${start.stderr || start.stdout}`);
        const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

        const sidequestDest = path.join(sqPath, scenario.sidequestPath);
        fs.mkdirSync(path.dirname(sidequestDest), { recursive: true });
        fs.writeFileSync(sidequestDest, "sidequest\n");
        assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, `sidequest submit failed for ${scenario.name}`);

        scenario.prepare(r, scenario.dirtyPath);

        const originTip = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
        const finish = await r.runSd(["sidequest", "finish", "feat"]);
        assert.notEqual(finish.status, 0, `${scenario.name} finish should block on overlapping dirty origin content`);
        assert.match(finish.stdout, /origin worktree has uncommitted changes/i, `${scenario.name} finish reports the dirty origin worktree`);

        assert.equal(r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim(), originTip, `${scenario.name} finish leaves the origin ref unmoved`);
        assert.equal(JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state, "active", `${scenario.name} finish leaves the sidequest active`);
        assert.equal(fs.readFileSync(path.join(r.cwd, scenario.dirtyPath), "utf8"), dirtyBytes.toString("utf8"), `${scenario.name} finish preserves the dirty bytes`);
      } finally {
        r.destroy();
        fs.rmSync(root, { recursive: true, force: true });
      }
    }
  });
});
