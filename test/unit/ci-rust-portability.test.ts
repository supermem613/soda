import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const repoRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../..",
);

test("CI compiles and tests the Rust portability surface on Linux and macOS", () => {
  const workflow = readFileSync(
    path.join(repoRoot, ".github", "workflows", "ci.yml"),
    "utf8",
  );
  const jobStart = workflow.indexOf("  rust-portability-check:");

  assert.notEqual(jobStart, -1);
  const portabilityJob = workflow
    .slice(jobStart)
    .split(/\n {2}(?=\S)/, 1)[0];

  assert.match(
    portabilityJob,
    /name: Rust portability check \(\$\{\{ matrix\.os \}\}, non-release\)/,
  );
  assert.match(portabilityJob, /os: \[ubuntu-latest, macos-latest\]/);
  assert.match(portabilityJob, /npm run check:typescript-reference/);
  assert.match(
    portabilityJob,
    /cargo clippy --manifest-path rust\/Cargo\.toml --all-targets --all-features -- -D warnings/,
  );
  assert.match(portabilityJob, /cargo test --manifest-path rust\/Cargo\.toml/);
});
