// A sidequest folded in from a legacy per-repo registry must be born with the
// origin repo's canonical identity, the value `sd sidequest` matches on.
// Without it the migrated sidequest is invisible to resolution until a later
// `sd doctor fix`.
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { repoIdentity } from "../../src/workspace/repoIdentity.js";

describe("legacy sidequest migration carries repo identity", () => {
  it("stamps repoIdentity on entries folded from a legacy per-repo registry so they resolve", async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      // Establish the repo's soda workspace (and its repo identity) before
      // planting a legacy per-repo registry beside it.
      assert.equal((await r.runSd(["init"])).status, 0, "sd init establishes the workspace");
      const workspaceDir = r.workspaceRepoDir();
      fs.mkdirSync(workspaceDir, { recursive: true });
      const legacyPath = path.join(workspaceDir, "sidequests.json");
      fs.writeFileSync(
        legacyPath,
        JSON.stringify({
          version: 1,
          sidequests: {
            "old-sq": {
              name: "old-sq",
              path: path.join(workspaceDir, "worktrees", "old-sq"),
              wtName: "old-sq",
              originWtName: "main",
              stream: "old-sq",
              originStream: "default",
              originRef: "refs/heads/main",
              baseSha: "0".repeat(40),
              state: "active",
              createdAt: new Date(0).toISOString(),
            },
          },
        }),
        "utf8",
      );

      // Any sidequest verb runs the one-time legacy migration first.
      const list = await r.runSd(["sidequest", "list"]);
      assert.equal(list.status, 0, list.stdout);

      const globalRegistryPath = path.join(r.home, ".sd", "sidequests.json");
      const registry = /* SAFETY: asserted as { sidequests: Record<string, { repoRoot: string; repoIdentity?: string }>; }. */ JSON.parse(fs.readFileSync(globalRegistryPath, "utf8")) as {
        sidequests: Record<string, { repoRoot: string; repoIdentity?: string }>;
      };
      const entry = registry.sidequests["old-sq"];
      assert.ok(entry, "the legacy entry is folded into the global registry");
      assert.match(
        String(entry.repoIdentity),
        /^repo:[0-9a-f-]{36}$/,
        "the folded entry carries a canonical, well-formed repo identity",
      );
      assert.equal(
        entry.repoIdentity,
        String(repoIdentity(entry.repoRoot)),
        "the stamped identity equals the identity computed from the entry's repoRoot",
      );

      const data = (/* SAFETY: asserted as { data: Array<{ name: string }> }. */ JSON.parse(list.stdout) as { data: Array<{ name: string }> }).data;
      assert.ok(
        data.some((e) => e.name === "old-sq"),
        "the migrated sidequest is resolvable by sd sidequest list",
      );
    } finally {
      r.destroy();
    }
  });
});
