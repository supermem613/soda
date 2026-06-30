import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

type JsonEnvelope = {
  ok: boolean;
  command: string;
  data?: Array<Record<string, unknown>>;
  error?: string;
  hint?: string;
};

function parseJson(stdout: string): JsonEnvelope {
  return JSON.parse(stdout) as JsonEnvelope;
}

describe("label", () => {
  it("creates a lightweight tag at HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "init"]] });
    try {
      const out = await r.runSd(["label", "release-1"]);
      assert.equal(out.status, 0, out.stderr);

      const envelope = parseJson(out.stdout);
      assert.equal(envelope.ok, true);
      assert.equal(envelope.command, "label");
      assert.equal((envelope.data?.[0] as Record<string, unknown> | undefined)?.action, "created");

      const tagName = r.runGit(["tag", "--list", "release-1"]).stdout.trim();
      assert.equal(tagName, "release-1");

      const head = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const tagTarget = r.runGit(["rev-parse", "refs/tags/release-1"]).stdout.trim();
      assert.equal(tagTarget, head);
    } finally {
      r.destroy();
    }
  });

  it("creates an annotated tag and deletes it", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "init"]] });
    try {
      const create = await r.runSd(["label", "-t", "release message", "release-2"]);
      assert.equal(create.status, 0, create.stderr);

      const objectType = r.runGit(["for-each-ref", "--format=%(objecttype)", "refs/tags/release-2"]).stdout.trim();
      assert.equal(objectType, "tag");

      const deleteOut = await r.runSd(["label", "-o", "release-2"]);
      assert.equal(deleteOut.status, 0, deleteOut.stderr);

      const envelope = parseJson(deleteOut.stdout);
      assert.equal(envelope.ok, true);
      assert.equal((envelope.data?.[0] as Record<string, unknown> | undefined)?.action, "deleted");
      assert.equal(r.runGit(["tag", "--list", "release-2"]).stdout.trim(), "");
    } finally {
      r.destroy();
    }
  });
});
