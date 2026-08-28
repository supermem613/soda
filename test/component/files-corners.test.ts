import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

type JsonRecord = JsonObject;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonRecord[] } {
  return /* SAFETY: asserted as { ok: boolean; command: string; data?: JsonRecord[] }. */ JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonRecord[] };
}

function data(stdout: string): JsonRecord[] {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "files");
  assert.ok(Array.isArray(json.data));
  return /* SAFETY: asserted as JsonRecord[]. */ json.data as JsonRecord[];
}

describe("files / revisions and globs", () => {
  it("lists the tracked files in the current checkout", async () => {
    const r = new TestRepo({
      seed: [
        ["src/app.ts", "export const x = 1;\n", "seed app"],
        ["docs/readme.md", "# docs\n", "seed docs"],
      ],
    });
    try {
      const out = await r.runSd(["files", "docs/**", "src/**"]);
      assert.equal(out.status, 0, out.stderr);
      const paths = data(out.stdout).map((record) => String(record.path)).sort();
      assert.deepEqual(paths, ["docs/readme.md", "src/app.ts"]);
    } finally {
      r.destroy();
    }
  });

  it("supports a path glob pinned to an earlier revision", async () => {
    const r = new TestRepo({ seed: [["src/app.ts", "v1\n", "initial"]] });
    try {
      r.writeFile("src/app.ts", "v2\n");
      r.runGit(["add", "src/app.ts"]);
      r.runGit(["commit", "-qm", "update app"]);

      const out = await r.runSd(["files", "src/**@HEAD~1"]);
      assert.equal(out.status, 0, out.stderr);
      const paths = data(out.stdout).map((record) => String(record.path));
      assert.deepEqual(paths, ["src/app.ts"]);
    } finally {
      r.destroy();
    }
  });
});
