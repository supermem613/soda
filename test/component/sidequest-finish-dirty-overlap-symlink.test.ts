import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs, setHostFs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";

import { TestRepo, canSymlink } from "./harness.js";

// Real-disk only: this scenario builds a symlink/junction ancestor and asserts
// finish still refuses. MemFs does not model traversal through a symlinked
// directory, so keep the case out of the MemoryPal dirty-overlap file.
setHostFs(null);

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-overlap-symlink-")));
}

describe("sd sidequest finish blocks on a dirty symlink ancestor", () => {
  it("finish still blocks on OVERLAPPING dirty origin path through a symlink/junction", async () => {
    const dirtyBytes = Buffer.from([0x00, 0x01, 0x02, 0x03, 0x0a]);
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"], ["b.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const sidequestDest = path.join(sqPath, "link", "file.txt");
      fs.mkdirSync(path.dirname(sidequestDest), { recursive: true });
      fs.writeFileSync(sidequestDest, "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const dirtyPath = "link/child.txt";
      if (!canSymlink(r)) {
        fs.mkdirSync(path.dirname(path.join(r.cwd, dirtyPath)), { recursive: true });
        fs.writeFileSync(path.join(r.cwd, dirtyPath), dirtyBytes);
      } else {
        const targetDir = path.join(r.cwd, "link-target");
        fs.mkdirSync(targetDir, { recursive: true });
        const linkPath = path.join(r.cwd, "link");
        fs.symlinkSync(targetDir, linkPath, process.platform === "win32" ? "junction" : "dir");
        fs.writeFileSync(path.join(r.cwd, dirtyPath), dirtyBytes);
      }

      const originTip = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish should block on overlapping dirty origin content");
      assert.match(finish.stdout, /origin worktree has uncommitted changes/i, "finish reports the dirty origin worktree");

      assert.equal(r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim(), originTip, "finish leaves the origin ref unmoved");
      assert.equal(JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state, "active", "finish leaves the sidequest active");
      assert.equal(fs.existsSync(path.join(r.cwd, "link")), true, "preserve the symlink ancestor on disk");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
