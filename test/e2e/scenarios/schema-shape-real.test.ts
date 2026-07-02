import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import * as os from "node:os";
import * as path from "node:path";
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

describe("schema shape: declared output.schema matches emitted shape (real)", () => {
  it("apply emits [{ cl, fileCount, paths }] matching its declared schema", { skip: skipAll }, async () => {
    const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-schema-shape-"));
    const dpkPath = path.join(tempDir, "p.dpk");
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const declared = declaredSchema("apply");
      assert.match(declared, /^\[/, `apply schema should be an array: ${declared}`);
      await r.open("edit", ["a.txt"]);
      await r.runSd(["pack", "default", "-o", dpkPath]);
      await r.runSd(["revert", "-a"]);
      const data = dataOf(await r.runSd(["apply", dpkPath]), "apply") as Array<Record<string, unknown>>;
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
});
