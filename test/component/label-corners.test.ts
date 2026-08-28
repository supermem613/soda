import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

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

describe("label", () => {
  it("creates a lightweight tag at HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "init"]] });
    try {
      const out = await r.runSd(["label", "release-1"]);
      assert.equal(out.status, 0, out.stderr);

      const envelope = parseJson(out.stdout);
      assert.equal(envelope.ok, true);
      assert.equal(envelope.command, "label");
      assert.equal((/* SAFETY: asserted as JsonObject | undefined. */ envelope.data?.[0] as JsonObject | undefined)?.action, "created");

      const tagName = r.runGit(["tag", "--list", "release-1"]).stdout.trim();
      assert.equal(tagName, "release-1");

      const head = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const tagTarget = r.runGit(["rev-parse", "refs/tags/release-1"]).stdout.trim();
      assert.equal(tagTarget, head);
    } finally {
      r.destroy();
    }
  });

  it("creates an annotated tag and deletes it", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "init"]] });
    try {
      const create = await r.runSd(["label", "-d", "release message", "release-2"]);
      assert.equal(create.status, 0, create.stderr);

      const tagName = r.runGit(["tag", "--list", "release-2"]).stdout.trim();
      assert.equal(tagName, "release-2");

      const deleteOut = await r.runSd(["label", "delete", "release-2"]);
      assert.equal(deleteOut.status, 0, deleteOut.stderr);

      const envelope = parseJson(deleteOut.stdout);
      assert.equal(envelope.ok, true);
      assert.equal((/* SAFETY: asserted as JsonObject | undefined. */ envelope.data?.[0] as JsonObject | undefined)?.action, "deleted");
      assert.equal(r.runGit(["tag", "--list", "release-2"]).stdout.trim(), "");
    } finally {
      r.destroy();
    }
  });
});
