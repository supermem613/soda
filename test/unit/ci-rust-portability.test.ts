import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const repoRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../..",
);

test("CI pins the Rust toolchain and checks release-profile builds across platform lanes", () => {
  const workflow = readFileSync(
    path.join(repoRoot, ".github", "workflows", "ci.yml"),
    "utf8",
  );
  const windowsStart = workflow.indexOf("  windows-rust-lint:");
  const jobStart = workflow.indexOf("  rust-portability-check:");

  assert.notEqual(windowsStart, -1);
  assert.notEqual(jobStart, -1);
  const windowsJob = workflow
    .slice(windowsStart)
    .split(/\n {2}(?=\S)/, 1)[0];
  const portabilityJob = workflow
    .slice(jobStart)
    .split(/\n {2}(?=\S)/, 1)[0];

  assert.match(windowsJob, /uses: dtolnay\/rust-toolchain@1\.97\.0/);
  assert.match(portabilityJob, /uses: dtolnay\/rust-toolchain@1\.97\.0/);
  assert.match(
    portabilityJob,
    /name: Rust portability check \(\$\{\{ matrix\.os \}\}, no distribution\)/,
  );
  assert.match(portabilityJob, /os: \[ubuntu-latest, macos-latest\]/);
  assert.match(portabilityJob, /npm run check:typescript-reference/);
  assert.match(
    portabilityJob,
    /cargo build --manifest-path rust\/Cargo\.toml --locked --release --bin sd/,
  );
  assert.match(
    portabilityJob,
    /cargo clippy --manifest-path rust\/Cargo\.toml --all-targets --all-features -- -D warnings/,
  );
  assert.match(portabilityJob, /cargo test --manifest-path rust\/Cargo\.toml/);
  assert.match(
    windowsJob,
    /cargo build --manifest-path rust\\Cargo\.toml --locked --release --bin sd/,
  );
});
