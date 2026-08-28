import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

// The single-creator invariant: `.sd` is created only by an establishing verb
// (`init`/`clone`/`connect`) through `initializeOrAdopt`. Every other repo-scoped
// command must fail loud with "run `sd init`" and leave the git-only repo
// untouched. `sd status` is the sole diagnostic exception: it reports
// `initialized: false` and still creates nothing.

// A representative slice of the non-establishing command surface. Each entry
// carries the minimal argv that lets commander parse so dispatch reaches the
// gate. Commands with required positionals get a benign placeholder.
const GATED_COMMANDS: string[][] = [
  ["opened"],
  ["files", "placeholder"],
  ["diff"],
  ["pull"],
  ["push"],
  ["sync"],
  ["submit"],
  ["conflicts"],
  ["stream"],
  ["history"],
  ["shelf", "list"],
  ["labels"],
  ["journal", "list"],
  ["change"],
  ["revert"],
  ["undo", "evt-placeholder"],
  ["redo", "evt-placeholder"],
];

function assertGated(out: { status: number; stdout: string }, command: string): void {
  assert.notEqual(out.status, 0, `${command} should exit non-zero on a git-only repo`);
  const js = /* SAFETY: asserted as { ok?: boolean; error?: string; hint?: string }. */ JSON.parse(out.stdout) as { ok?: boolean; error?: string; hint?: string };
  assert.equal(js.ok, false, `${command} should return an error envelope: ${out.stdout}`);
  const text = `${js.error ?? ""} ${js.hint ?? ""}`;
  assert.ok(/sd init/.test(text), `${command} should tell the user to run \`sd init\`: ${out.stdout}`);
}

describe("single-creator invariant", () => {
  for (const argv of GATED_COMMANDS) {
    const command = argv.join(" ");
    it(`\`sd ${command}\` fails loud and creates no .sd on a git-only repo`, async () => {
      const repo = new TestRepo({ autoInit: false });
      try {
        const sdDir = path.join(repo.cwd, ".sd");
        assert.ok(!fs.existsSync(sdDir), "precondition: repo starts without .sd");

        const out = await repo.runSd(argv);
        assertGated(out, command);
        assert.ok(!fs.existsSync(sdDir), `\`sd ${command}\` must not create .sd`);
      } finally {
        repo.destroy();
      }
    });
  }

  it("`sd init` creates a valid .sd workspace", async () => {
    const repo = new TestRepo({ autoInit: false });
    try {
      const sdDir = path.join(repo.cwd, ".sd");
      assert.ok(!fs.existsSync(sdDir), "precondition: repo starts without .sd");

      const initOut = await repo.runSd(["init"]);
      assert.equal(initOut.status, 0, `sd init failed: ${initOut.stderr || initOut.stdout}`);

      assert.ok(fs.existsSync(path.join(sdDir, "meta.json")), "init must write .sd/meta.json");
      const repoId = fs.readFileSync(path.join(sdDir, "repo-id"), "utf8").trim();
      assert.ok(repoId.length > 0, "init must mint a non-empty .sd/repo-id");

      const status = await repo.runSd(["status"]);
      const js = /* SAFETY: asserted as { data: { summary: { initialized: boolean } } }. */ JSON.parse(status.stdout) as { data: { summary: { initialized: boolean } } };
      assert.equal(js.data.summary.initialized, true, `status should report initialized:true after init: ${status.stdout}`);
    } finally {
      repo.destroy();
    }
  });

  it("`sd status` reports initialized:false on a git-only repo and creates no .sd", async () => {
    const repo = new TestRepo({ autoInit: false });
    try {
      const sdDir = path.join(repo.cwd, ".sd");
      assert.ok(!fs.existsSync(sdDir), "precondition: repo starts without .sd");

      const status = await repo.runSd(["status"]);
      assert.equal(status.status, 0, `status should succeed on a git-only repo: ${status.stderr || status.stdout}`);
      const js = /* SAFETY: asserted as { ok: boolean; data: { summary: { initialized: boolean } } }. */ JSON.parse(status.stdout) as { ok: boolean; data: { summary: { initialized: boolean } } };
      assert.equal(js.ok, true, `status should return ok on a git-only repo: ${status.stdout}`);
      assert.equal(js.data.summary.initialized, false, `status should report initialized:false: ${status.stdout}`);
      assert.ok(!fs.existsSync(sdDir), "status must not create .sd on a git-only repo");
    } finally {
      repo.destroy();
    }
  });
});
