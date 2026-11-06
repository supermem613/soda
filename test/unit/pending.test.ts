import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { normalizePath, findOpenedFile, ensureChangelist, parsePendingV3, readPending, resetPendingOwnershipToV3, withOwnershipCheckpoint } from "../../src/workspace/pending.js";
import { pendingPath } from "../../src/workspace/paths.js";
import type { PendingState, PendingStateV3 } from "../../src/domain/types.js";
import type { JsonObject } from "../../src/domain/json.js";

describe("workspace/pending", () => {
  const changelists = {
    default: {
      description: "pending work",
      files: [{ workspacePath: "/a/b.ts", depotPath: "//depot/a/b.ts", action: "edit", type: "text", haveRev: "head", openedAt: "" }],
      createdAt: "",
      updatedAt: "",
    },
  };

  it("decodes v3 whole-file pending state without inventing split checkpoints", () => {
    const state = { version: 3, changelists };
    assert.deepEqual(parsePendingV3(state), state);
  });

  it("rejects shared-file memberships that have no ownership checkpoint", () => {
    const state = {
      version: 3,
      changelists: {
        default: changelists.default,
        A: { ...changelists.default, description: "second owner" },
      },
    };
    assert.throws(() => parsePendingV3(state, "shared pending state"), {
      code: "PENDING_STATE_INVALID",
    });
  });

  for (const owner of ["D", "default"]) {
    it(`derives ${owner} membership from the checkpoint and preserves every ambiguity candidate`, () => {
      const file = { ...changelists.default.files[0], action: "edit" as const };
      const other = { ...file, workspacePath: "/a/other.ts", depotPath: "//depot/a/other.ts" };
      const base = Buffer.from("a\nb\nc\n");
      const checkpoint = createOwnershipCheckpoint({
        kind: "text",
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
        base: base.toString("base64"), work: Buffer.from("A\nBC\nD\n").toString("base64"),
        regions: [
          { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
          { id: "bc", kind: "unresolved", claims: [{ id: "b", cl: "B" }, { id: "c", cl: "C" }],
            baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
          { id: "d", kind: "edit", cl: owner, baseStart: 2, baseLines: 1, workStart: 2, workLines: 1 },
        ],
      });
      const pending: PendingStateV3 = {
        version: 3,
        changelists: {
          default: { ...changelists.default, files: [file, other] },
          A: { ...changelists.default, description: "keep A", files: [file] },
          B: { ...changelists.default, description: "keep B", files: [file] },
          C: { ...changelists.default, description: "keep C", files: [file] },
          stale: { ...changelists.default, description: "keep unrelated", files: [file, other] },
        },
      };
      const original = JSON.stringify(pending);
      const after = withOwnershipCheckpoint(pending, file.depotPath, checkpoint);
      assert.deepEqual(after.ownership?.[file.depotPath], checkpoint);
      assert.deepEqual(after.changelists.A, pending.changelists.A);
      assert.deepEqual(after.changelists.B, pending.changelists.B);
      assert.deepEqual(after.changelists.C, pending.changelists.C);
      assert.deepEqual(after.changelists.stale.files, [other]);
      assert.deepEqual(after.changelists[owner].files,
        owner === "default" ? [file, other] : [{ ...file, auto: false }]);
      if (owner === "D") {
        assert.deepEqual(after.changelists.default.files, [other]);
      }
      assert.equal(JSON.stringify(pending), original);
    });
  }

  it("refuses conflicting opened identities before building an ownership after-state", () => {
    const file = { ...changelists.default.files[0], action: "edit" as const };
    const pending: PendingStateV3 = {
      version: 3,
      changelists: {
        default: { ...changelists.default, files: [file] },
        A: { ...changelists.default, files: [{ ...file, haveRev: "different-base" }] },
      },
    };
    const checkpoint = createOwnershipCheckpoint({
      kind: "unresolved-file", baseIdentity: null, base: null, work: null, claims: [{ id: "a", cl: "A" }],
    });
    assert.throws(() => withOwnershipCheckpoint(pending, file.depotPath, checkpoint), { code: "PENDING_STATE_INVALID" });
  });

  it("retains a prepared whole-file submit without copying work images", () => {
    const transition = {
      version: 1,
      operationId: "submit-operation",
      command: "submit",
      args: ["-c", "default"],
      sourcePending: "1".repeat(64),
      stagedPending: "2".repeat(64),
      head: { sha: "a".repeat(40), ref: "refs/heads/main" },
      refs: [{ kind: "ref", name: "refs/heads/main", before: "a".repeat(40), after: "b".repeat(40) }],
      files: [{
        path: "a/b.ts", depotPath: "//depot/a/b.ts", images: {},
        beforeCheckpoint: null, afterCheckpoint: null,
        beforeOwners: ["default"], afterOwners: [], workBefore: "3".repeat(64),
      }],
    };
    const state = { version: 3, changelists, transition };
    assert.deepEqual(parsePendingV3(state), state);
  });

  it("resets old split and whole-file memberships to one deduplicated default owner", () => {
    const first = changelists.default.files[0];
    const second = { ...first, workspacePath: "/a/c.ts", depotPath: "//depot/a/c.ts" };
    const original = {
      default: { ...changelists.default, files: [] },
      A: { ...changelists.default, description: "split A", files: [first] },
      B: { ...changelists.default, description: "split B and whole file", files: [first, second] },
    };
    assert.deepEqual(resetPendingOwnershipToV3({
      version: 2,
      changelists: original,
      chunkOwnership: { "//depot/a/b.ts": [{ headStart: 2, headLines: 1, cl: "A", sig: "old" }] },
    }), {
      version: 3,
      changelists: {
        default: { ...original.default, files: [first, second] },
        A: { ...original.A, files: [] },
        B: { ...original.B, files: [] },
      },
    });
  });

  for (const version of [1, 2]) {
    it(`reads legacy v${version} work in default without rewriting the store`, () => {
      const root = fs.mkdtempSync(path.join(os.tmpdir(), "sd-pending-compat-"));
      try {
        const file = pendingPath(root, "main");
        const first = changelists.default.files[0];
        const second = { ...first, workspacePath: "/a/c.ts", depotPath: "//depot/a/c.ts" };
        const block = { op: "submit", reason: "review required" };
        const original = {
          default: { ...changelists.default, files: [] },
          A: { ...changelists.default, files: [first], blocks: [block] },
          B: { ...changelists.default, files: [first, second] },
        };
        const legacy: JsonObject = { version, changelists: original };
        if (version === 2) {
          legacy.chunkOwnership = { "//depot/a/b.ts": [{ headStart: 2, headLines: 1, cl: "A", sig: "old" }] };
        }
        const raw = JSON.stringify(legacy, null, 2) + "\n";
        fs.mkdirSync(path.dirname(file), { recursive: true });
        fs.writeFileSync(file, raw);
        assert.deepEqual(readPending(root, "main"), {
          version: 3,
          changelists: {
            default: { ...original.default, files: [first, second], blocks: [block] },
            A: { ...original.A, files: [] },
            B: { ...original.B, files: [] },
          },
        });
        assert.equal(fs.readFileSync(file, "utf8"), raw);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });
  }

  it("keeps submit protection on the owner that receives migrated work", () => {
    const block = { op: "submit", reason: "review required" };
    const original = {
      default: { ...changelists.default, files: [] },
      A: { ...changelists.default, blocks: [block] },
    };
    assert.deepEqual(resetPendingOwnershipToV3({ version: 2, changelists: original }), {
      version: 3,
      changelists: {
        default: { ...original.default, files: original.A.files, blocks: [block] },
        A: { ...original.A, files: [] },
      },
    });
  });

  it("gives v3 readers an explicit doctor migration instruction for legacy state", () => {
    assert.throws(() => parsePendingV3({ version: 2, changelists }), {
      name: "SodaError",
      code: "PENDING_SCHEMA_UNSUPPORTED",
      hint: "Run sd doctor fix to migrate existing work to default. Use only the upgraded Soda CLI after migration.",
    });
  });

  it("gives v3 readers an upgrade instruction for future state", () => {
    assert.throws(() => parsePendingV3({ version: 4, changelists }), {
      name: "SodaError",
      code: "PENDING_SCHEMA_UNSUPPORTED",
      hint: "Run sd doctor to inspect the state, then upgrade Soda to a version that supports it.",
    });
  });

  it("rejects a second ownership authority in v3 state", () => {
    assert.throws(() => parsePendingV3({ version: 3, changelists, ownership: {}, chunkOwnership: {} }), {
      name: "SodaError",
      code: "PENDING_STATE_INVALID",
      hint: "Run sd doctor. Restore the verified pending-state archive before retrying.",
    });
  });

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
    const state: PendingState = { version: 3, changelists: {} };
    assert.equal(findOpenedFile(state, "/a/b.ts"), null);
  });

  it("findOpenedFile returns cl+file when opened", () => {
    const state: PendingState = {
      version: 3,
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
    const state: PendingState = { version: 3, changelists: {} };
    const ch = ensureChangelist(state, "1234.5");
    assert.equal(state.changelists["1234.5"], ch);
    assert.deepEqual(ch.files, []);
  });

  it("ensureChangelist returns existing if present", () => {
    const existing = { description: "x", files: [], createdAt: "", updatedAt: "" };
    const state: PendingState = { version: 3, changelists: { "1234.5": existing } };
    const ch = ensureChangelist(state, "1234.5");
    assert.equal(ch, existing);
  });
});
