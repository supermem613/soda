// Refresh the measured costs in test/contracts/ledger.json from the most recent
// runner report.
//
// Classification (class, why, plan) is human judgement and is preserved
// verbatim. Only the measured fields move: spawns, gitMs, soloMs and tests.
//
// Prefer the report from one full gate (fastest complete path; contracts included):
//
//   npm run ci
//   node scripts/refresh-contract-ledger.mjs
//
// Do not run a standalone full test/contracts/** lane as green proof or as a
// second suite before/after ci. A focused contract path is fine only when you
// intentionally remeasure a named file during RED/GREEN.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const ledgerPath = path.join(repoRoot, "test", "contracts", "ledger.json");
const reportPath = path.join(repoRoot, "test-results", "soda-tests.json");

const ledger = JSON.parse(readFileSync(ledgerPath, "utf8"));
const report = JSON.parse(readFileSync(reportPath, "utf8"));

const measured = new Map();
for (const file of report.files ?? []) {
  const source = file.file.replace(/\\/g, "/").replace(/\.test\.js$/, ".test.ts");
  if (!source.startsWith("test/contracts/")) {
    continue;
  }
  measured.set(source, {
    spawns: file.gitSpawns ?? 0,
    gitMs: Math.round(file.gitMs ?? 0),
    soloMs: Math.round(file.durationMs ?? 0),
    tests: file.tests ?? 0,
  });
}

if (measured.size === 0) {
  console.error("No contract files in the report. Run the contract lane first; see the header of this script.");
  process.exit(1);
}

// These numbers arm an exact gate, so a report that under-executed the lane must
// be refused rather than written. Both cases below still list every file, so the
// completeness check further down cannot catch them.
if (report.namePattern) {
  console.error(
    `Report was produced with --name ${JSON.stringify(report.namePattern)}, so spawn and test counts are filtered. ` +
      "Re-run the contract lane without --name before refreshing.",
  );
  process.exit(1);
}

const everyRowUntimed = [...measured.values()].every((row) => row.gitMs === 0);
if (everyRowUntimed) {
  console.error(
    "Every contract row reports gitMs 0, which is the MemoryPal signature: git timing is production-PAL only. " +
      "Re-run the contract lane on the production PAL before refreshing, or the gate will be armed with counts from a different backend.",
  );
  process.exit(1);
}

const emptyFiles = [...measured.entries()].filter(([, row]) => row.tests === 0).map(([file]) => file);
if (emptyFiles.length > 0) {
  console.error(`Refusing to record 0 tests for: ${emptyFiles.join(", ")}. The run did not execute those files.`);
  process.exit(1);
}

const missing = Object.keys(ledger.files).filter((file) => !measured.has(file));
if (missing.length > 0) {
  console.error(
    `Report covers ${measured.size} contract files but the ledger lists ${Object.keys(ledger.files).length}. ` +
      `Refusing to write a partial refresh; missing: ${missing.join(", ")}`,
  );
  process.exit(1);
}

const rows = [];
for (const [file, entry] of Object.entries(ledger.files)) {
  const next = measured.get(file);
  rows.push({ file, deltaSpawns: next.spawns - entry.spawns, ...next });
  Object.assign(entry, next);
}

// Keep the file ordered by cost so the next target is the top debt row.
const ordered = Object.entries(ledger.files).sort((a, b) => b[1].soloMs - a[1].soloMs);
ledger.files = Object.fromEntries(ordered);
ledger.measuredOn = new Date().toISOString().slice(0, 10);
ledger.laneSpawns = ordered.reduce((total, [, entry]) => total + entry.spawns, 0);
ledger.debtSoloMs = ordered
  .filter(([, entry]) => entry.class === "debt")
  .reduce((total, [, entry]) => total + entry.soloMs, 0);

writeFileSync(ledgerPath, `${JSON.stringify(ledger, null, 2)}\n`);

const moved = rows.filter((row) => row.deltaSpawns !== 0);
console.log(`Refreshed ${rows.length} entries. Lane ${ledger.laneSpawns} spawns, debt ${Math.round(ledger.debtSoloMs / 1000)}s.`);
if (moved.length > 0) {
  console.log("Spawn counts moved:");
  for (const row of moved.sort((a, b) => a.deltaSpawns - b.deltaSpawns)) {
    console.log(`  ${row.deltaSpawns > 0 ? "+" : ""}${row.deltaSpawns}  ${row.file}`);
  }
  console.log("An increase needs a perf-budgets justification; a decrease should ratchet the budget down.");
}
