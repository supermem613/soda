import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-finish-desc-")));
}

describe("sd sidequest finish description", () => {
  it("uses the author's description as the merge subject while keeping the machine receipt resolvable", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const subject = "Retire the six unused winch skills";
      const finish = await r.runSd(["sidequest", "finish", "feat", "-d", subject]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const mergeCommit = JSON.parse(finish.stdout).data[0].receipt.mergeCommit;

      const log = r.runGitIn(r.cwd, ["log", "-1", "--format=%B", mergeCommit]);
      assert.equal(log.status, 0, log.stderr);
      const message = log.stdout;
      assert.equal(message.split("\n")[0], subject, "the merge subject is the author's description of the change");
      assert.match(message, /(^|\n)Sidequest-Name: feat(\n|$)/, "the machine receipt stays in the trailer block");

      const inspect = await r.runSd(["sidequest", "inspect", mergeCommit]);
      assert.equal(inspect.status, 0, `inspect failed: ${inspect.stderr || inspect.stdout}`);
      assert.equal(JSON.parse(inspect.stdout).data[0].name, "feat", "inspect still resolves the merge to its sidequest");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses a single description for a batch finish", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      if (start.status !== 0) {
        throw new Error(`start failed: ${start.stderr || start.stdout}`);
      }
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      const submit = await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"]);
      if (submit.status !== 0) {
        throw new Error(`submit failed: ${submit.stderr || submit.stdout}`);
      }

      const finish = await r.runSd(["sidequest", "finish", "-a", "-d", "one subject for many folds"]);
      assert.notEqual(finish.status, 0, `batch finish unexpectedly succeeded: ${finish.stderr || finish.stdout}`);
      const combined = `${finish.stdout}\n${finish.stderr}`;
      assert.match(combined, /description cannot be applied to a batch finish/i, `unexpected batch finish output: ${combined}`);

      const list = await r.runSd(["sidequest", "list"]);
      const entries = /* SAFETY: asserted as Array<{ name?: string; state?: string }>. */ JSON.parse(list.stdout).data as Array<{ name?: string; state?: string }>;
      const featEntry = entries.find((entry) => entry.name === "feat");
      assert.ok(featEntry && featEntry.state === "active", `expected feat to remain active after refusal: ${list.stdout}`);
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
