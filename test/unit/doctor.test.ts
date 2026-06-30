import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

// Smoke test: doctor module loads and runChecks-style shape is intact.
// Real environment checks belong in test/integration/.
describe("doctor", () => {
  it("imports without error", async () => {
    const mod = await import("../../src/commands/doctor.js");
    assert.equal(typeof mod.doctorCommand, "function");
  });

  it("the node check passes on a supported Node (>=22, matching package.json engines)", async () => {
    const { runChecks } = await import("../../src/commands/doctor.js");
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-doctor-unit-"));
    try {
      const node = (await runChecks({
        workingDir: dir,
        host: {
          out: () => {},
          err: () => {},
          setExitCode: () => {},
          exit: (code) => {
            throw new Error(`unexpected exit ${code}`);
          },
          exitCode: () => 0,
          homeDir: () => dir,
        },
      }, false)).find((c) => c.name === "node");
      assert.ok(node, "node check present");
      assert.equal(node!.ok, true, `node check must pass on the running supported Node ${process.versions.node}`);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
