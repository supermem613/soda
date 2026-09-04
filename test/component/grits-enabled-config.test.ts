import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import path from "node:path";

import { TestRepo } from "./harness.js";
import { fs } from "../../src/platform/hostFs.js";

interface ConfigEnvelope {
  ok: boolean;
  command: string;
  data: Array<{ key: string; value: string }>;
}

function configEnvelope(stdout: string): ConfigEnvelope {
  return /* SAFETY: asserted as ConfigEnvelope. */ JSON.parse(stdout) as ConfigEnvelope;
}

describe("grits.enabled config", () => {
  it("reports grits disabled by default", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const result = await r.runSd(["config", "get", "grits.enabled"]);

      assert.equal(result.status, 0, result.stdout);
      assert.deepEqual(configEnvelope(result.stdout).data, [
        { key: "grits.enabled", value: "false" },
      ]);
    } finally {
      r.destroy();
    }
  });

  it("rejects workspace writes", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const result = await r.runSd(["config", "set", "grits.enabled", "true"]);

      assert.equal(result.status, 1, result.stdout);
      assert.match(result.stdout, /soda: config key grits\.enabled is profile-only\./);
    } finally {
      r.destroy();
    }
  });

  it("ignores a workspace value when resolving the effective setting", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      fs.mkdirSync(path.join(r.cwd, ".sd"), { recursive: true });
      fs.writeFileSync(
        path.join(r.cwd, ".sd", "config.json"),
        `${JSON.stringify({ version: 1, grits: { enabled: "true" } }, null, 2)}\n`,
        "utf8",
      );

      const result = await r.runSd(["config", "get", "grits.enabled"]);

      assert.equal(result.status, 0, result.stdout);
      assert.deepEqual(configEnvelope(result.stdout).data, [
        { key: "grits.enabled", value: "false" },
      ]);
    } finally {
      r.destroy();
    }
  });
});
