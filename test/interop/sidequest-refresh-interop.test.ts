import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { TestRepo, distAvailable, supportsSidequestRefreshInterop } from "../e2e/harness.js";

const skipAll = !distAvailable();
const skipSidequestInterop = skipAll || !supportsSidequestRefreshInterop()
  ? "sidequest refresh interop is skipped in the current environment"
  : false;

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-root-")));
}

describe("sidequest refresh interop", () => {
  it("refreshes a child sidequest from its immediate originRef", { skip: skipSidequestInterop }, async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const parentStart = await r.runSd(["sidequest", "start", "parent", "--root", root]);
      assert.equal(parentStart.status, 0, `parent start failed: ${parentStart.stderr || parentStart.stdout}`);
      const parentSqPath = (JSON.parse(parentStart.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(parentSqPath, "parent.txt"), "parent\n");
      assert.equal((await r.runSdIn(parentSqPath, ["submit", "-d", "parent work"])).status, 0, "submit in parent sidequest");

      const childStart = await r.runSdIn(parentSqPath, ["sidequest", "start", "child", "--root", root]);
      assert.equal(childStart.status, 0, `child start failed: ${childStart.stderr || childStart.stdout}`);
      const childPath = (JSON.parse(childStart.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(childPath, "child.txt"), "child\n");
      const childSubmit = await r.runSdIn(childPath, ["submit", "-d", "child work"]);
      assert.equal(childSubmit.status, 0, `submit in child sidequest failed: ${childSubmit.stderr || childSubmit.stdout}`);

      fs.writeFileSync(path.join(parentSqPath, "parent-after.txt"), "parent-after\n");
      assert.equal((await r.runSdIn(parentSqPath, ["submit", "-d", "parent advance"])).status, 0, "advance parent sidequest");

      const refresh = await r.runSd(["sidequest", "refresh", "child"]);
      assert.equal(refresh.status, 0, `child refresh failed: ${refresh.stderr || refresh.stdout}`);
      const refreshed = JSON.parse(refresh.stdout).data[0] as { status?: string };
      assert.equal(refreshed.status, "refreshed", "child refresh reports refreshed");

      const childTip = r.runGit(["rev-parse", "refs/sd/streams/child"]).stdout.trim();
      const parentTip = r.runGit(["rev-parse", "refs/sd/streams/parent"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", childTip]).stdout.trim().split(/\s+/).slice(1);
      assert.ok(parents.includes(parentTip), "child refresh rebases onto the parent sidequest stream tip");
      assert.equal(fs.readFileSync(path.join(childPath, "parent-after.txt"), "utf8"), "parent-after\n", "child refresh carries the parent-side change");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
