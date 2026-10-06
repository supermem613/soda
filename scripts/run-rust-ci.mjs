import { spawnSync } from "node:child_process";

const commands = [
  ["cargo", ["fmt", "--manifest-path", "rust/Cargo.toml", "--all", "--", "--check"]],
  [
    "cargo",
    [
      "clippy",
      "--manifest-path",
      "rust/Cargo.toml",
      "--all-targets",
      "--all-features",
      "--",
      "-D",
      "warnings",
    ],
  ],
  ["cargo", ["test", "--manifest-path", "rust/Cargo.toml"]],
  [
    "cargo",
    [
      "test",
      "--manifest-path",
      "rust/tools/soda-lints/Cargo.toml",
    ],
  ],
  [
    "cargo",
    [
      "run",
      "--quiet",
      "--manifest-path",
      "rust/tools/soda-lints/Cargo.toml",
      "--",
      "check",
      "--baseline",
      "rust/soda-lints-baseline.tsv",
      "rust/src",
    ],
  ],
];

for (const [command, args] of commands) {
  const result = spawnSync(command, args, {
    stdio: "inherit",
    shell: false,
  });
  if (result.error) {
    console.error(`${command} failed to start: ${result.error.message}`);
    process.exit(1);
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}
