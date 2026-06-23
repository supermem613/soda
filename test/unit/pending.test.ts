import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { normalizePath, findOpenedFile, ensureChangelist } from "../../src/workspace/pending.js";
import type { PendingState } from "../../src/domain/types.js";

describe("workspace/pending", () => {
  it("normalizePath converts backslashes to slashes", () => {
    assert.equal(normalizePath("C:\\foo\\bar").includes("/"), true);
  });

  it("normalizePath lowercases on Windows only", () => {
    const n = normalizePath("/foo/Bar.TS");
    if (process.platform === "win32") {
      assert.equal(n, "/foo/bar.ts");
    } else {
      assert.equal(n, "/foo/Bar.TS");
    }
  });

  it("findOpenedFile returns null when not opened", () => {
    const state: PendingState = { version: 1, changelists: {} };
    assert.equal(findOpenedFile(state, "/a/b.ts"), null);
  });

  it("findOpenedFile returns cl+file when opened", () => {
    const state: PendingState = {
      version: 1,
      changelists: {
        default: {
          description: "",
          files: [
            { workspacePath: "/a/b.ts", depotPath: "//depot/a/b.ts", action: "edit", type: "text", haveRev: "1", openedAt: "" },
          ],
          createdAt: "",
          updatedAt: "",
        },
      },
    };
    const found = findOpenedFile(state, "/a/b.ts");
    assert.equal(found?.cl, "default");
    assert.equal(found?.file.action, "edit");
  });

  it("ensureChangelist creates if missing", () => {
    const state: PendingState = { version: 1, changelists: {} };
    const ch = ensureChangelist(state, "1234.5");
    assert.equal(state.changelists["1234.5"], ch);
    assert.deepEqual(ch.files, []);
  });

  it("ensureChangelist returns existing if present", () => {
    const existing = { description: "x", files: [], createdAt: "", updatedAt: "" };
    const state: PendingState = { version: 1, changelists: { "1234.5": existing } };
    const ch = ensureChangelist(state, "1234.5");
    assert.equal(ch, existing);
  });
});
