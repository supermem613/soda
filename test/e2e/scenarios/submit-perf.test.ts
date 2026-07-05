import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { TestRepo } from "../harness.js";

// Proves the universal perf breakdown captures a real mutating command end to
// end: submit runs unchanged, but with perf enabled its report carries both the
// runtime:* lifecycle spans and the git:<verb> spans emitted by runGitRaw. This
// is the whole point of Approach B: instrumentation lives in the shared runtime
// and git funnel, so submit needs zero perf-specific code.
interface PerfReport {
  schemaVersion: number;
  phases: Array<{ name?: string }>;
}

describe("submit perf breakdown", () => {
  it("captures git:<verb> and runtime:* spans for submit with no submit code change", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const open = await repo.open("edit", ["a.txt"], { content: "changed\n" });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      const r = await repo.runSdRaw(["submit", "-d", "perf submit", "--perf"]);
      assert.equal(r.status, 0, r.stderr || r.stdout);
      const payload = JSON.parse(r.stdout) as { ok: boolean; command: string };
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "submit");
      assert.ok(r.stderr.includes("perf report:"), r.stderr);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      assert.ok(fs.existsSync(perfDir), perfDir);
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected a single perf report, got ${files.join(",")}`);
      const report = JSON.parse(fs.readFileSync(path.join(perfDir, files[0]), "utf8")) as PerfReport;

      assert.equal(report.schemaVersion, 1);
      assert.ok(Array.isArray(report.phases) && report.phases.length > 0, JSON.stringify(report));

      const names = report.phases.map((phase) => phase.name).filter((n): n is string => typeof n === "string");
      const gitSpans = names.filter((n) => n.startsWith("git:"));
      const runtimeSpans = names.filter((n) => n.startsWith("runtime:"));
      assert.ok(gitSpans.length > 0, `expected git:<verb> spans, got: ${names.join(", ")}`);
      assert.ok(runtimeSpans.length > 0, `expected runtime:* spans, got: ${names.join(", ")}`);
    } finally {
      repo.destroy();
    }
  });
});
