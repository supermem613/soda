import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

type JsonEnvelope = {
  ok: boolean;
  command: string;
  data?: Array<JsonObject>;
  error?: string;
  hint?: string;
};

function parseJson(stdout: string): JsonEnvelope {
  return /* SAFETY: asserted as JsonEnvelope. */ JSON.parse(stdout) as JsonEnvelope;
}

function labelNames(envelope: JsonEnvelope): string[] {
  return (envelope.data ?? [])
    .map((row) => row.label)
    .filter((value): value is string => isRuntimeString(value));
}

describe("labels", () => {
  it("lists the labels created in the repository", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "init"]] });
    try {
      await r.runSd(["label", "release-1"]);
      await r.runSd(["label", "-d", "release 2", "release-2"]);

      const out = await r.runSd(["labels"]);
      assert.equal(out.status, 0, out.stderr);

      const envelope = parseJson(out.stdout);
      assert.equal(envelope.ok, true);
      assert.equal(envelope.command, "labels");
      const names = labelNames(envelope).sort();
      assert.deepEqual(names, ["release-1", "release-2"]);
    } finally {
      r.destroy();
    }
  });

  it("filters labels by a pattern", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "init"]] });
    try {
      await r.runSd(["label", "release-1"]);
      await r.runSd(["label", "release-2"]);
      await r.runSd(["label", "hotfix-1"]);

      const out = await r.runSd(["labels", "release-*"]);
      assert.equal(out.status, 0, out.stderr);

      const envelope = parseJson(out.stdout);
      assert.equal(envelope.ok, true);
      const names = labelNames(envelope).sort();
      assert.deepEqual(names, ["release-1", "release-2"]);
    } finally {
      r.destroy();
    }
  });
});
