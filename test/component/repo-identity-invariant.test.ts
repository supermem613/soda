// Invariant guard: every sidequest registry write must carry a canonical repo
// identity, and that stored identity must equal the identity freshly computed
// from the entry's own repoRoot backlink. This is the durable property that
// keeps `sd sidequest` resolution independent of the path spelling.
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { repoIdentity } from "../../src/workspace/repoIdentity.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-id-inv-")));
}

describe("sidequest registry writes carry canonical repo identity", () => {
  it("persists a well-formed repoIdentity on start that matches the identity computed from the entry", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      const registryPath = path.join(r.home, ".sd", "sidequests.json");
      const registry = /* SAFETY: asserted as { sidequests: Record<string, { repoRoot: string; repoIdentity?: string }>; }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as {
        sidequests: Record<string, { repoRoot: string; repoIdentity?: string }>;
      };
      const entry = registry.sidequests.feat;
      assert.ok(entry, "start wrote a registry entry");
      assert.match(
        String(entry.repoIdentity),
        /^repo:[0-9a-f-]{36}$/,
        "the entry carries a canonical, well-formed repo identity",
      );
      assert.equal(
        entry.repoIdentity,
        String(repoIdentity(entry.repoRoot)),
        "the stored identity equals the identity computed from the entry's repoRoot",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
