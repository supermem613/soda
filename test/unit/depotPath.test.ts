import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { workspaceToDepot, depotToWorkspace, isDepotPath, DEPOT_PREFIX } from "../../src/domain/depotPath.js";
import path from "node:path";

describe("depotPath", () => {
  const repoRoot = process.platform === "win32" ? "C:\\repos\\foo" : "/repos/foo";

  it("maps workspace to depot", () => {
    const abs = path.join(repoRoot, "src", "main.ts");
    assert.equal(workspaceToDepot(abs, repoRoot), "//depot/src/main.ts");
  });

  it("maps depot to workspace", () => {
    const back = depotToWorkspace("//depot/src/main.ts", repoRoot);
    assert.equal(back, path.join(repoRoot, "src", "main.ts"));
  });

  it("recognizes depot paths", () => {
    assert.equal(isDepotPath("//depot/foo"), true);
    assert.equal(isDepotPath("/abs"), false);
    assert.equal(isDepotPath("rel"), false);
  });

  it("DEPOT_PREFIX is //depot/", () => {
    assert.equal(DEPOT_PREFIX, "//depot/");
  });

  it("throws on path outside repo", () => {
    assert.throws(() => workspaceToDepot("/elsewhere/bad.ts", repoRoot), /path is not under repo root/);
  });
});
