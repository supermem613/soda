// Cross-checks each reshaped command's DECLARED output.schema (from `sd schema`)
// against the SHAPE it actually emits: container kind (object vs array) and the
// top-level field names. The catalog's output.schema strings are free text, so
// without this they can drift from reality unnoticed. Pairs with
// schema.test.ts (which checks the opened entry's wording) by validating the
// real runtime payload.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema } from "../../../src/registry.js";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function declaredSchema(command: string): string {
  const schema = buildSchema("1.0.0") as {
    commands: Array<{ path: string[]; output?: { schema?: string } }>;
  };
  const entry = schema.commands.find((c) => c.path.join(" ") === command);
  assert.ok(entry, `command ${command} missing from schema`);
  return entry!.output?.schema ?? "";
}

function dataOf(res: { status: number; stdout: string; stderr: string }, command: string): unknown {
  assert.equal(res.status, 0, `${command} failed: ${res.stderr}\n${res.stdout}`);
  const parsed = JSON.parse(res.stdout) as { ok: boolean; command: string; data: unknown };
  assert.equal(parsed.ok, true, `${command} not ok: ${res.stdout}`);
  return parsed.data;
}

// Object-shaped commands: declared schema is a `{ ... }`, data is a non-array
// object, and every named top-level key is present in both the declaration and
// the runtime payload.
const objectCases: Array<{ command: string; args: string[]; keys: string[]; setup?: (r: TestRepo) => void }> = [
  { command: "opened", args: ["opened"], keys: ["changelists", "conflicts"] },
  { command: "status", args: ["status"], keys: ["branch", "files", "conflicts"] },
  { command: "log", args: ["log"], keys: ["streams"] },
  { command: "filelog", args: ["filelog", "a.txt"], keys: ["files"] },
];

describe("schema shape: declared output.schema matches emitted shape", () => {
  for (const c of objectCases) {
    it(`${c.command} emits an object with ${c.keys.join("/")} matching its declared schema`, { skip: skipAll }, async () => {
      const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
      try {
        c.setup?.(r);
        const declared = declaredSchema(c.command);
        assert.ok(declared.trim().startsWith("{"), `${c.command} schema should be an object: ${declared}`);
        const data = dataOf(await r.runSd(c.args), c.command);
        assert.ok(data && typeof data === "object" && !Array.isArray(data), `${c.command} data must be an object`);
        for (const k of c.keys) {
          assert.ok(k in (data as Record<string, unknown>), `${c.command} data missing key ${k}`);
          assert.match(declared, new RegExp(`\\b${k}\\b`), `${c.command} schema must mention ${k}`);
        }
      } finally {
        r.destroy();
      }
    });
  }

  it("conflicts emits an array matching its declared schema", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const declared = declaredSchema("conflicts");
      assert.match(declared, /\]\s*\(|\[\]|\}\[\]/, `conflicts schema should be an array: ${declared}`);
      const data = dataOf(await r.runSd(["conflicts"]), "conflicts");
      assert.ok(Array.isArray(data), "conflicts data must be an array");
    } finally {
      r.destroy();
    }
  });

  // List-of-one-record commands: declared schema is `[{ ... }]`, data is an
  // array whose first record carries the named fields (notably the explicit
  // `paths` array that replaced the old string|string[] cardinality).
  it("pack emits [{ cl, file, fileCount, paths }] matching its declared schema", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const declared = declaredSchema("pack");
      assert.match(declared, /^\[/, `pack schema should be an array: ${declared}`);
      await r.open("edit", ["a.txt"]);
      const data = dataOf(await r.runSd(["pack", "default", "-o", "p.dpk"]), "pack") as Array<Record<string, unknown>>;
      assert.ok(Array.isArray(data) && data.length === 1, "pack data must be a one-record array");
      for (const k of ["cl", "file", "fileCount", "paths"]) {
        assert.ok(k in data[0], `pack record missing ${k}`);
        assert.match(declared, new RegExp(`\\b${k}\\b`), `pack schema must mention ${k}`);
      }
      assert.ok(Array.isArray(data[0].paths), "pack paths must be an explicit array");
    } finally {
      r.destroy();
    }
  });

  it("apply emits [{ cl, fileCount, paths }] matching its declared schema", { skip: skipAll }, async () => {
    // .gitignore *.dpk so the packed archive is not itself auto-discovered and
    // then deleted by `revert -a` before apply reads it.
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"], [".gitignore", "*.dpk\n", "ignore dpk"]] });
    try {
      const declared = declaredSchema("apply");
      assert.match(declared, /^\[/, `apply schema should be an array: ${declared}`);
      await r.open("edit", ["a.txt"]);
      await r.runSd(["pack", "default", "-o", "p.dpk"]);
      await r.runSd(["revert", "-a"]);
      const data = dataOf(await r.runSd(["apply", "p.dpk"]), "apply") as Array<Record<string, unknown>>;
      assert.ok(Array.isArray(data) && data.length === 1, "apply data must be a one-record array");
      for (const k of ["cl", "fileCount", "paths"]) {
        assert.ok(k in data[0], `apply record missing ${k}`);
        assert.match(declared, new RegExp(`\\b${k}\\b`), `apply schema must mention ${k}`);
      }
      assert.ok(Array.isArray(data[0].paths), "apply paths must be an explicit array");
    } finally {
      r.destroy();
    }
  });

  it("undo emits [{ cl, undoOf, paths }] matching its declared schema", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const declared = declaredSchema("undo");
      assert.match(declared, /^\[/, `undo schema should be an array: ${declared}`);
      await r.open("edit", ["a.txt"]);
      const sub = await r.runSd(["submit", "-d", "edit a"]);
      const change = String((JSON.parse(sub.stdout) as { data: Array<{ submittedChange: string }> }).data[0].submittedChange);
      const data = dataOf(await r.runSd(["undo", change]), "undo") as Array<Record<string, unknown>>;
      assert.ok(Array.isArray(data) && data.length === 1, "undo data must be a one-record array");
      for (const k of ["cl", "undoOf", "paths"]) {
        assert.ok(k in data[0], `undo record missing ${k}`);
        assert.match(declared, new RegExp(`\\b${k}\\b`), `undo schema must mention ${k}`);
      }
      assert.ok(Array.isArray(data[0].paths), "undo paths must be an explicit array");
    } finally {
      r.destroy();
    }
  });
});
