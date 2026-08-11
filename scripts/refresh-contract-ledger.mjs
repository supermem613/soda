// Refresh measured spawn counts in test/contracts/ledger.json from the latest
// npm run ci report (test-results/soda-tests.json). Keeps optional pin text.
//
//   npm run ci
//   node scripts/refresh-contract-ledger.mjs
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
  const source = String(file.file).split(String.fromCharCode(92)).join("/").replace(/.test.js$/, ".test.ts");
  if (!source.startsWith("test/contracts/")) {
    continue;
  }
  measured.set(source, {
    spawns: file.gitSpawns ?? 0,
    tests: file.tests ?? 0,
  });
}

if (measured.size === 0) {
  console.error("No contract files in the report. Run npm run ci first.");
  process.exit(1);
}
if (report.namePattern) {
  console.error("Report used --name; re-run full ci without filters.");
  process.exit(1);
}
const emptyFiles = [...measured.entries()].filter(([, row]) => row.tests === 0).map(([f]) => f);
if (emptyFiles.length > 0) {
  console.error(`Refusing 0 tests for: ${emptyFiles.join(", ")}`);
  process.exit(1);
}
const missing = Object.keys(ledger.files).filter((file) => !measured.has(file));
if (missing.length > 0) {
  console.error(`Partial report; missing: ${missing.join(", ")}`);
  process.exit(1);
}

const rows = [];
for (const [file, entry] of Object.entries(ledger.files)) {
  const next = measured.get(file);
  rows.push({ file, deltaSpawns: next.spawns - entry.spawns });
  entry.spawns = next.spawns;
}

const ordered = Object.entries(ledger.files).sort((a, b) => b[1].spawns - a[1].spawns);
ledger.files = Object.fromEntries(ordered);
ledger.measuredOn = new Date().toISOString().slice(0, 10);
ledger.laneSpawns = ordered.reduce((total, [, entry]) => total + entry.spawns, 0);
delete ledger.debtSoloMs;

writeFileSync(ledgerPath, `${JSON.stringify(ledger, null, 2)}
`);

const moved = rows.filter((row) => row.deltaSpawns !== 0);
console.log(`Refreshed ${rows.length} entries. Lane ${ledger.laneSpawns} spawns.`);
if (moved.length > 0) {
  console.log("Spawn counts moved:");
  for (const row of moved.sort((a, b) => a.deltaSpawns - b.deltaSpawns)) {
    console.log(`  ${row.deltaSpawns > 0 ? "+" : ""}${row.deltaSpawns}  ${row.file}`);
  }
}
