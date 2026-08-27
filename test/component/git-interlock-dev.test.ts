import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { TestRepo } from "./harness.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

function doctorData(stdout: string): Array<{ name?: string; ok?: boolean; detail?: string; hint?: string }> {
  return (/* SAFETY: asserted as { data: Array<{ name?: string; ok?: boolean; detail?: string; hint?: string }> }. */ JSON.parse(stdout) as { data: Array<{ name?: string; ok?: boolean; detail?: string; hint?: string }> }).data;
}

describe("git interlock developer bypass", () => {
  it("disables, reports, and re-enables raw git commit blocking via sd dev", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const statusBootstrap = await repo.runSd(["status"]);
      assert.equal(statusBootstrap.status, 0, combineOutput(statusBootstrap));

      repo.writeFile("tracked.txt", "changed\n");
      const add = repo.runGit(["add", "tracked.txt"]);
      assert.equal(add.status, 0, `git add tracked.txt failed: ${combineOutput(add)}`);

      const disable = await repo.runSd(["dev", "git-interlock", "disable", "-d", "interop"]);
      assert.equal(disable.status, 0, `dev disable failed: ${combineOutput(disable)}`);
      assert.match(combineOutput(disable), /disabled/i);

      const commit = repo.runGit(["commit", "-m", "dev bypass"]);
      assert.equal(commit.status, 0, `expected raw git commit to succeed when disabled: ${combineOutput(commit)}`);

      const doctor = await repo.runSd(["doctor"]);
      assert.equal(doctor.status, 1, `doctor should report unhealthy when developer-disabled: ${combineOutput(doctor)}`);
      const interlockRecord = doctorData(doctor.stdout).find((entry) => entry.name === "git-interlock");
      assert.ok(interlockRecord, "doctor output should include git-interlock");
      assert.equal(interlockRecord!.ok, false);
      assert.match(interlockRecord!.detail ?? "", /developer/i);
      assert.match(interlockRecord!.hint ?? "", /sd dev git-interlock enable/i);

      const status = await repo.runSd(["dev", "git-interlock", "status"]);
      assert.equal(status.status, 0, `dev status failed: ${combineOutput(status)}`);
      assert.match(combineOutput(status), /disabled/i);
      assert.match(combineOutput(status), /interop/i);

      const enable = await repo.runSd(["dev", "git-interlock", "enable"]);
      assert.equal(enable.status, 0, `dev enable failed: ${combineOutput(enable)}`);
      assert.match(combineOutput(enable), /enabled/i);

      const enabledStatus = await repo.runSd(["dev", "git-interlock", "status"]);
      assert.equal(enabledStatus.status, 0, `dev status after enable failed: ${combineOutput(enabledStatus)}`);
      assert.match(combineOutput(enabledStatus), /enabled/i);
      assert.doesNotMatch(combineOutput(enabledStatus), /disabled/i);
    } finally {
      repo.destroy();
    }
  });
});
