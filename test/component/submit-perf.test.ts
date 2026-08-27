import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { beginUndoCapture } from "../../src/journal/undo.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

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
  it("captures only durable workspace state in submit's before snapshot", async () => {
    const repo = new TestRepo({
      seed: [["a.txt", "a\n", "base a"]],
    });
    const backend = getHostFs();
    const originalCopy = backend.copyFileSync.bind(backend);
    const capturedKinds = new Set<string>();
    const capturedCopies: string[] = [];
    try {
      const pendingWorktreeFiles = Array.from({ length: 200 }, (_, index) => `pending-${index}.txt`);
      for (const rel of pendingWorktreeFiles) {
        repo.writeFile(rel, "pending\n");
      }
      const add = await repo.runSd(["assign", "-c", "default", ...pendingWorktreeFiles]);
      assert.equal(add.status, 0, add.stderr || add.stdout);
      const workspaceDir = repoWorkspaceDir(repo.cwd);

      backend.copyFileSync = /* SAFETY: asserted as typeof backend.copyFileSync. */ ((src: Parameters<typeof originalCopy>[0], dest: Parameters<typeof originalCopy>[1], mode?: number): void => {
        if (isRuntimeString(src)) {
          if (path.resolve(src).startsWith(`${path.resolve(workspaceDir)}${path.sep}`)) {
            capturedKinds.add("workspace");
            capturedCopies.push("workspace");
          } else if (path.resolve(src).startsWith(`${path.resolve(repo.cwd)}${path.sep}`)) {
            capturedKinds.add("worktree");
            capturedCopies.push("worktree");
          }
        }
        originalCopy(src, dest, mode);
      }) as typeof backend.copyFileSync;

      const capture = beginUndoCapture(
        { repoRoot: repo.cwd, workspaceDir, wtName: "main", homeDir: repo.home },
        "submit",
        ["submit", "-d", "snapshot scope"],
        "submit-snapshot-scope",
      );
      assert.equal(capture.eligible, true, capture.reason);
      assert.ok(capture.before);
      const manifest = /* SAFETY: asserted as { workspaceFiles: number; worktreeFiles: number; }. */ JSON.parse(fs.readFileSync(path.join(capture.before.file, "manifest.json"), "utf8")) as {
        workspaceFiles: number;
        worktreeFiles: number;
      };
      const observed = { workspaceFiles: manifest.workspaceFiles, worktreeFiles: manifest.worktreeFiles };
      const expectedWorkspaceFiles = capturedCopies.filter((kind) => kind === "workspace").length;
      assert.deepEqual(
        [...capturedKinds].sort(),
        ["workspace"],
        `captured kinds ${JSON.stringify([...capturedKinds].sort())} against expected ["workspace"]; manifest.worktreeFiles reported as ${manifest.worktreeFiles} where 0 was expected; observed ${JSON.stringify(observed)}`,
      );
      assert.equal(manifest.worktreeFiles, 0, `observed ${JSON.stringify(observed)}`);
      assert.equal(manifest.workspaceFiles, expectedWorkspaceFiles, `observed ${JSON.stringify(observed)}`);
    } finally {
      backend.copyFileSync = originalCopy;
      repo.destroy();
    }
  });

  it("captures git:<verb> and runtime:* spans for submit with no submit code change", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const open = await repo.open("edit", ["a.txt"], { content: "changed\n" });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      const r = await repo.runSdRaw(["submit", "-d", "perf submit", "-z"]);
      assert.equal(r.status, 0, r.stderr || r.stdout);
      const payload = /* SAFETY: asserted as { ok: boolean; command: string }. */ JSON.parse(r.stdout) as { ok: boolean; command: string };
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "submit");
      assert.ok(r.stderr.includes("perf report:"), r.stderr);

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      assert.ok(fs.existsSync(perfDir), perfDir);
      const files = fs.readdirSync(perfDir);
      assert.equal(files.length, 1, `expected a single perf report, got ${files.join(",")}`);
      const report = /* SAFETY: asserted as PerfReport. */ JSON.parse(fs.readFileSync(path.join(perfDir, files[0]), "utf8")) as PerfReport;

      assert.equal(report.schemaVersion, 1);
      assert.ok(Array.isArray(report.phases) && report.phases.length > 0, JSON.stringify(report));

      const names = report.phases.map((phase) => phase.name).filter((n): n is string => isRuntimeString(n));
      const gitSpans = names.filter((n) => n.startsWith("git:"));
      const runtimeSpans = names.filter((n) => n.startsWith("runtime:"));
      assert.ok(gitSpans.length > 0, `expected git:<verb> spans, got: ${names.join(", ")}`);
      assert.ok(runtimeSpans.length > 0, `expected runtime:* spans, got: ${names.join(", ")}`);
    } finally {
      repo.destroy();
    }
  });
});
