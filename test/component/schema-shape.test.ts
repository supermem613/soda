// Cross-checks each reshaped command's DECLARED output.schema (from `sd schema`)
// against the SHAPE it actually emits: container kind (object vs array) and the
// top-level field names. The catalog's output.schema strings are free text, so
// without this they can drift from reality unnoticed. Pairs with
// schema.test.ts (which checks the opened entry's wording) by validating the
// real runtime payload.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { buildSchema } from "../../src/registry.js";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../../src/domain/runtime-type.js";

function declaredSchema(command: string): string {
  const schema = /* SAFETY: asserted as { commands: Array<{ path: string[]; output?: { schema?: string } }>; }. */ buildSchema("1.0.0") as {
    commands: Array<{ path: string[]; output?: { schema?: string } }>;
  };
  const entry = schema.commands.find((c) => c.path.join(" ") === command);
  assert.ok(entry, `command ${command} missing from schema`);
  return entry!.output?.schema ?? "";
}

function dataOf<T>(res: { status: number; stdout: string; stderr: string }, command: string): T {
  assert.equal(res.status, 0, `${command} failed: ${res.stderr}\n${res.stdout}`);
  const parsed = /* SAFETY: asserted as { ok: boolean; command: string; data: T }. */ JSON.parse(res.stdout) as { ok: boolean; command: string; data: T };
  assert.equal(parsed.ok, true, `${command} not ok: ${res.stdout}`);
  return parsed.data;
}

// Object-shaped commands: declared schema is a `{ ... }`, data is a non-array
// object, and every named top-level key is present in both the declaration and
// the runtime payload. We skip declaration checks for status because Wave 1 keeps
// the registry schema string reserved for the later schema pass.
const objectCases: Array<{ command: string; args: string[]; keys: string[]; setup?: (r: TestRepo) => void; schemaKeys?: string[] }> = [
  { command: "opened", args: ["opened"], keys: ["changelists", "conflicts"] },
  { command: "status", args: ["status"], keys: ["summary", "files", "conflicts"], schemaKeys: [] },
  { command: "history", args: ["history"], keys: ["streams", "submitted"] },
  { command: "filelog", args: ["filelog", "a.txt"], keys: ["files"] },
];

describe("schema shape: declared output.schema matches emitted shape", () => {
  it("exposes help metadata fields in the schema catalog", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[]; description?: string; labeledExamples?: unknown[]; exitCodes?: unknown[]; seeAlso?: unknown[]; }>; }. */ buildSchema("1.0.0") as {
      commands: Array<{
        path: string[];
        description?: string;
        labeledExamples?: unknown[];
        exitCodes?: unknown[];
        seeAlso?: unknown[];
      }>;
    };
    const missing: string[] = [];
    for (const command of schema.commands) {
      const path = command.path.join(" ");
      if (!isRuntimeString(command.description) || command.description.trim().length === 0) {
        missing.push(`${path}: description`);
      }
      if (!Array.isArray(command.labeledExamples) || command.labeledExamples.length === 0) {
        missing.push(`${path}: labeledExamples`);
      }
      if (!Array.isArray(command.exitCodes) || command.exitCodes.length === 0) {
        missing.push(`${path}: exitCodes`);
      }
      if (!Array.isArray(command.seeAlso) || command.seeAlso.length === 0) {
        missing.push(`${path}: seeAlso`);
      }
    }
    assert.deepEqual(missing, [], `schema help metadata missing: ${missing.join("; ")}`);
  });

  for (const c of objectCases) {
    it(`${c.command} emits an object with ${c.keys.join("/")} matching its declared schema`, async () => {
      const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
      try {
        c.setup?.(r);
        const declared = declaredSchema(c.command);
        assert.ok(declared.trim().startsWith("{"), `${c.command} schema should be an object: ${declared}`);
        const data = dataOf(await r.runSd(c.args), c.command);
        assert.ok(data && isObjectOrNull(data) && !Array.isArray(data), `${c.command} data must be an object`);
        for (const k of c.keys) {
          assert.ok(k in (/* SAFETY: asserted as JsonObject. */ data as JsonObject), `${c.command} data missing key ${k}`);
        }
        for (const k of c.schemaKeys ?? c.keys) {
          assert.match(declared, new RegExp(`\\b${k}\\b`), `${c.command} schema must mention ${k}`);
        }
      } finally {
        r.destroy();
      }
    });
  }

  it("status summary carries blockedSubmit at the summary level for protected changelists", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const cl = "feature-x";
      assert.equal((await r.runSd(["change", cl])).status, 0);
      await r.open("edit", ["a.txt"], { cl, content: "a2\n" });
      assert.equal((await r.runSd(["change", "-b", cl, "-d", "protect"])).status, 0);

      const data = /* SAFETY: asserted as JsonObject. */ dataOf(await r.runSd(["status"]), "status") as JsonObject;
      assert.ok("summary" in data, "status data missing summary");
      const summary = /* SAFETY: asserted as JsonObject. */ data.summary as JsonObject;
      assert.ok(summary && isObjectOrNull(summary), "status summary should be an object");
      assert.ok(Array.isArray(summary.blockedSubmit), "status summary should expose blockedSubmit");
      assert.ok((/* SAFETY: asserted as string[]. */ summary.blockedSubmit as string[]).includes(cl), "status summary should list the blocked CL");
      const files = /* SAFETY: asserted as Array<JsonObject>. */ data.files as Array<JsonObject>;
      assert.ok(Array.isArray(files), "status data should keep files as an array");
      assert.ok(files.some((file) => file.path === "a.txt"), "status files should still report file entries");
    } finally {
      r.destroy();
    }
  });

  it("status schema declares mainRepo fields", () => {
    const declared = declaredSchema("status");
    for (const field of ["mainRepo", "root", "name", "repository", "remoteUrl"]) {
      assert.match(declared, new RegExp(`\\b${field}\\b`), `status schema must mention ${field}`);
    }
  });

  it("status uses summary and null branch on named streams", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const switched = await r.runSd(["stream", "create", "feature-x"]);
      assert.equal(switched.status, 0, `stream failed: ${switched.stderr}\n${switched.stdout}`);
      const data = /* SAFETY: asserted as JsonObject. */ dataOf(await r.runSd(["status"]), "status") as JsonObject;
      assert.ok("summary" in data, "status data missing summary");
      assert.ok(!("branch" in data), "status data should not have top-level branch");
      const summary = /* SAFETY: asserted as JsonObject. */ data.summary as JsonObject;
      assert.ok(summary && isObjectOrNull(summary), "status summary should be an object");
      assert.equal(summary.stream, "feature-x");
      assert.equal(summary.branch, null);
    } finally {
      r.destroy();
    }
  });

  it("conflicts emits an array matching its declared schema", async () => {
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
  it("pack emits [{ cl, file, fileCount, paths }] matching its declared schema", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const declared = declaredSchema("pack");
      assert.match(declared, /^\[/, `pack schema should be an array: ${declared}`);
      await r.open("edit", ["a.txt"]);
      const data = /* SAFETY: asserted as Array<JsonObject>. */ dataOf(await r.runSd(["pack", "default", "-o", "p.dpk"]), "pack") as Array<JsonObject>;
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

  it("apply emits [{ cl, fileCount, paths }] matching its declared schema", async () => {
    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-schema-shape-"));
    const dpkPath = path.join(tempDir, "p.dpk");
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const declared = declaredSchema("apply");
      assert.match(declared, /^\[/, `apply schema should be an array: ${declared}`);
      await r.open("edit", ["a.txt"]);
      const packed = await r.runSd(["pack", "default", "-o", dpkPath]);
      assert.equal(packed.status, 0, packed.stderr || packed.stdout);
      await r.runSd(["revert", "-a"]);
      const data = /* SAFETY: asserted as Array<JsonObject>. */ dataOf(await r.runSd(["apply", dpkPath]), "apply") as Array<JsonObject>;
      assert.ok(Array.isArray(data) && data.length === 1, "apply data must be a one-record array");
      for (const k of ["cl", "fileCount", "paths"]) {
        assert.ok(k in data[0], `apply record missing ${k}`);
        assert.match(declared, new RegExp(`\\b${k}\\b`), `apply schema must mention ${k}`);
      }
      assert.ok(Array.isArray(data[0].paths), "apply paths must be an explicit array");
    } finally {
      try {
        fs.rmSync(tempDir, { recursive: true, force: true });
      } finally {
        r.destroy();
      }
    }
  });

  it("revert emits [{ cl, revertOf, paths }] for submitted-change inverses matching its declared schema", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const declared = declaredSchema("revert");
      assert.match(declared, /\[/, `revert schema should include an array shape: ${declared}`);
      await r.open("edit", ["a.txt"]);
      const sub = await r.runSd(["submit", "-d", "edit a"]);
      const change = String((/* SAFETY: asserted as { data: Array<{ submittedChange: string }> }. */ JSON.parse(sub.stdout) as { data: Array<{ submittedChange: string }> }).data[0].submittedChange);
      const data = /* SAFETY: asserted as Array<JsonObject>. */ dataOf(await r.runSd(["revert", change]), "revert") as Array<JsonObject>;
      assert.ok(Array.isArray(data) && data.length === 1, "revert data must be a one-record array");
      for (const k of ["cl", "revertOf", "paths"]) {
        assert.ok(k in data[0], `revert record missing ${k}`);
        assert.match(declared, new RegExp(`\\b${k}\\b`), `revert schema must mention ${k}`);
      }
      assert.ok(Array.isArray(data[0].paths), "revert paths must be an explicit array");
    } finally {
      r.destroy();
    }
  });
});
