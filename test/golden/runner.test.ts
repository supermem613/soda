// Golden corpus runner for soda.
//
// Each scenario in `scenarios.ts` is a fully reproducible sd invocation:
//   setup -> args -> expected normalized stdout (and optionally stderr).
//
// Run via `npm test` (this file is picked up like any other *.test.ts).
//
// To regenerate goldens after an intentional output change run:
//   node scripts/update-goldens.mjs [name-substring]
//
// Snapshots live under `test/golden/corpus/<scenario>/`:
//   - stdout.txt          normalized stdout (LF, placeholders for sha/ts/path)
//   - stderr.txt          normalized stderr (optional; only if scenario captures it)
//   - exit-code.txt       integer exit code (optional, defaults to 0)

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { distAvailable, normalize } from "../e2e/harness.js";
import { scenarios } from "./scenarios.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const CORPUS = path.join(HERE, "corpus");

const skipAll = !distAvailable();

describe("golden corpus", () => {
  for (const sc of scenarios) {
    const dir = path.join(CORPUS, sc.name);
    const expectedStdoutPath = path.join(dir, "stdout.txt");
    const expectedStderrPath = path.join(dir, "stderr.txt");
    const expectedExitPath = path.join(dir, "exit-code.txt");

    const hasGolden = fs.existsSync(expectedStdoutPath);
    const reason = !distAvailable()
      ? "dist missing"
      : !hasGolden
        ? `no golden captured at ${path.relative(process.cwd(), expectedStdoutPath)}`
        : sc.skip ?? "";

    const opts = reason ? { skip: reason } : {};

    it(sc.name, opts, async () => {
      const { repo, result } = await sc.run();
      try {
        const normCtx = { cwd: repo.cwd, home: repo.home };
        const actualStdout = normalize(result.stdout, normCtx);
        const actualStderr = normalize(result.stderr, normCtx);

        const expectedStdout = normalize(fs.readFileSync(expectedStdoutPath, "utf8"), normCtx);
        assert.equal(actualStdout, expectedStdout, "stdout mismatch");

        if (fs.existsSync(expectedStderrPath)) {
          const expectedStderr = normalize(fs.readFileSync(expectedStderrPath, "utf8"), normCtx);
          assert.equal(actualStderr, expectedStderr, "stderr mismatch");
        }

        if (fs.existsSync(expectedExitPath)) {
          const expectedExit = parseInt(fs.readFileSync(expectedExitPath, "utf8").trim(), 10);
          assert.equal(result.status, expectedExit, "exit code mismatch");
        } else {
          assert.equal(result.status, 0, `unexpected non-zero exit ${result.status}`);
        }
      } finally {
        repo.destroy();
      }
    });
  }

  it("at least one golden scenario is registered", { skip: skipAll }, () => {
    assert.ok(scenarios.length > 0, "no golden scenarios registered");
  });
});
