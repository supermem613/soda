// P0 regression gate for the cloud-only "no such sidequest" failure.
//
// Root cause: the sidequest registry identifies a repo by comparing raw path
// strings with `samePath`, which is meant to canonicalize via
// `fs.realpathSync.native`. That native call is unreachable through the hostFs
// proxy, so `samePath` silently degrades to `path.resolve(a) === path.resolve(b)`.
// `path.resolve` normalizes separators and `.`/`..` but never case, so any
// difference in the recorded repoRoot path FORM versus the refresh-time form
// yields a false-negative identity match and `sd sidequest refresh <name>`
// reports "no such sidequest" even though the entry exists. This is the exact
// class that fails on the Windows CI runner (D:\a\soda\soda path forms) while
// passing on the maintainer's machine.
//
// The identity must be independent of the path spelling. This test pins the
// good state: refresh RESOLVES the child regardless of the repoRoot casing.
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "../harness.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-ident-")));
}

function rewriteSidequestRepoRoot(r: TestRepo, name: string, repoRoot: string): void {
  const p = path.join(r.home, ".sd", "sidequests.json");
  const registry = JSON.parse(fs.readFileSync(p, "utf8")) as {
    sidequests: Record<string, Record<string, unknown>>;
  };
  registry.sidequests[name] = { ...registry.sidequests[name], repoRoot };
  fs.writeFileSync(p, JSON.stringify(registry, null, 2) + "\n");
}

// Case-insensitive filesystems (Windows) treat a drive-letter case variant as
// the SAME directory, which is precisely the runner condition. On case-
// sensitive filesystems the variant would be a genuinely different directory,
// so the scenario is only meaningful on win32.
if (process.platform === "win32") {
  describe("sd sidequest — repo identity is independent of path spelling", () => {
    it("refreshes a sidequest whose recorded repoRoot differs only by drive-letter case", async () => {
      const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
      const root = mkRoot();
      try {
        const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
        assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

        // Simulate the runner recording the repoRoot in a different path FORM
        // than the one derived at refresh time: same directory, toggled drive
        // letter case. `path.resolve` preserves the case difference, so a raw
        // string compare false-negatives while true identity is unchanged.
        const caseVariant = r.cwd.charAt(0) === r.cwd.charAt(0).toUpperCase()
          ? r.cwd.charAt(0).toLowerCase() + r.cwd.slice(1)
          : r.cwd.charAt(0).toUpperCase() + r.cwd.slice(1);
        assert.notEqual(caseVariant, r.cwd, "the case variant must differ as a string");
        rewriteSidequestRepoRoot(r, "feat", caseVariant);

        const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
        assert.equal(
          refresh.status,
          0,
          `refresh must resolve the sidequest by identity, not path spelling: ${refresh.stderr || refresh.stdout}`,
        );
        assert.equal(
          JSON.parse(refresh.stdout).data[0].status,
          "up-to-date",
          "refresh targets the sidequest in the same repo",
        );
      } finally {
        r.destroy();
        fs.rmSync(root, { recursive: true, force: true });
      }
    });
  });
}
