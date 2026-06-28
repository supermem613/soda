// Parity oracle for the two Platform Abstraction Layers.
//
// The `dual` corpus in test/pal-manifest.json is a set of e2e scenarios whose
// assertions are PAL-agnostic: every commit SHA is normalized, and the checks
// pin exact command output. Running that one corpus of assertions against both
// the production PAL (real git) and the memory PAL (in-memory git backend) and
// requiring both to pass proves the two layers are behaviorally equivalent for
// those scenarios. If the memory backend ever diverged from real git for a
// covered operation, the shared assertions would fail under one PAL but not the
// other, and this oracle would go red.
//
// Usage: node test/parity.mjs

import { spawnSync } from "node:child_process";

const PALS = ["production", "memory"];
const results = [];

for (const pal of PALS) {
  console.log(`\n# Parity: running dual corpus on the ${pal} PAL`);
  const run = spawnSync(
    process.execPath,
    ["test/run.mjs", "--pal", pal, "--corpus", "dual", "--report", `test-results/parity-${pal}.json`],
    { stdio: "inherit", env: process.env },
  );
  results.push({ pal, status: run.status ?? -1 });
}

console.log("\n# Parity Summary");
let ok = true;
for (const r of results) {
  const verdict = r.status === 0 ? "pass" : "FAIL";
  if (r.status !== 0) {
    ok = false;
  }
  console.log(`#   ${r.pal.padEnd(11)} dual corpus -> ${verdict}`);
}

if (!ok) {
  console.error(
    "\n# Parity FAILED: the dual corpus did not pass identically on both PALs. " +
      "The memory backend has diverged from real git for a covered operation.",
  );
  process.exit(1);
}
console.log("\n# Parity OK: production and memory PALs agree on the dual corpus.");
process.exit(0);
