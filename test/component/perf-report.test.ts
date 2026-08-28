import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

describe("perf report", () => {
  it("perf off: no report and valid JSON stdout", async () => {
    const repo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    try {
      const r = await repo.runSdRaw(["status"]);
      assert.equal(r.status, 0, r.stderr);
      const payload = /* SAFETY: asserted as { ok: boolean }. */ JSON.parse(r.stdout) as { ok: boolean };
      assert.equal(payload.ok, true);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      assert.ok(!fs.existsSync(perfDir) || fs.readdirSync(perfDir).length === 0, perfDir);
      assert.equal(r.stderr.includes("perf report:"), false, r.stderr);
    } finally {
      repo.destroy();
    }
  });

  it("perf on via -z flag: writes report with runtime and git spans", async () => {
    const repo = new TestRepo({ seed: [["file.txt", "content\n", "seed"]] });
    try {
      const r = await repo.runSdRaw(["status", "-z"]);
      assert.equal(r.status, 0, r.stderr);
      const payload = /* SAFETY: asserted as { ok: boolean }. */ JSON.parse(r.stdout) as { ok: boolean };
      assert.equal(payload.ok, true);

      assert.ok(r.stderr.includes("perf report:"), r.stderr);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      assert.ok(fs.existsSync(perfDir), perfDir);
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected a single perf report, got ${files.join(",")}`);
      const reportPath = path.join(perfDir, files[0]);
      const report = /* SAFETY: asserted as { schemaVersion: number; phases: Array<{ name?: string }>; }. */ JSON.parse(fs.readFileSync(reportPath, "utf8")) as {
        schemaVersion: number;
        phases: Array<{ name?: string }>;
      };

      assert.equal(report.schemaVersion, 1);
      assert.ok(Array.isArray(report.phases), "report.phases should be an array");
      assert.ok(report.phases.length > 0, JSON.stringify(report));
      assert.ok(
        report.phases.some((phase) => isRuntimeString(phase.name) && phase.name.startsWith("git:"))
          || report.phases.some((phase) => isRuntimeString(phase.name) && phase.name.startsWith("runtime:")),
        JSON.stringify(report),
      );
    } finally {
      repo.destroy();
    }
  });
});
