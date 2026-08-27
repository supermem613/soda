// Ad-hoc validation script for the .dpk format. Not a CI test.
//
//   npx tsx scripts/validate-corpus.ts <dir>
//
// Walks <dir> recursively. For each .dpk file:
//   1. Open as PKZIP and locate _MANIFEST.
//   2. decodeManifest into PackMeta + records + integrations.
//   3. Tally success/fail by version, action, type, and OCD pattern.
//
// Reports a summary plus the first failure per category so you can spot
// format quirks the spec doesn't cover. Skips files larger than 200MB to
// keep runs bounded.

import fs from "node:fs";
import path from "node:path";
import { readArchive } from "../src/pack/zip.js";
import { decodeManifest } from "../src/pack/manifest.js";

const MAX_BYTES = 200 * 1024 * 1024;

interface BucketStats {
  ok: number;
  fail: number;
  firstFailure?: string;
}

interface Summary {
  total: number;
  ok: number;
  fail: number;
  byVersion: Map<number, BucketStats>;
  byAction: Map<string, BucketStats>;
  byType: Map<string, BucketStats>;
  byOcd: Map<string, BucketStats>;
  manifestSizes: { min: number; max: number; sum: number; count: number };
  withIntegrations: number;
}

function bucket(map: Map<string, BucketStats> | Map<number, BucketStats>, key: string | number): BucketStats {
  // Map.get is typed against the key type but Maps with mixed key
  // types compile cleanly; the helper centralizes the boilerplate.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const m = /* SAFETY: asserted as any. */ map as any;
  let b = m.get(key);
  if (!b) {
    b = /* SAFETY: asserted as BucketStats. */ { ok: 0, fail: 0 } as BucketStats;
    m.set(key, b);
  }
  return b;
}

function* walk(dir: string): Generator<string> {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      yield* walk(full);
    } else if (entry.isFile() && entry.name.toLowerCase().endsWith(".dpk")) {
      yield full;
    }
  }
}

async function main(): Promise<void> {
  const arg = process.argv[2];
  if (!arg) {
    console.error("usage: npx tsx scripts/validate-corpus.ts <dir>");
    process.exit(2);
  }
  const root = path.resolve(arg);
  if (!fs.existsSync(root)) {
    console.error(`directory not found: ${root}`);
    process.exit(2);
  }

  const sum: Summary = {
    total: 0,
    ok: 0,
    fail: 0,
    byVersion: new Map(),
    byAction: new Map(),
    byType: new Map(),
    byOcd: new Map(),
    manifestSizes: { min: Number.POSITIVE_INFINITY, max: 0, sum: 0, count: 0 },
    withIntegrations: 0,
  };

  const failures: { file: string; reason: string }[] = [];
  const start = Date.now();
  let processed = 0;

  for (const file of walk(root)) {
    sum.total++;
    const stat = fs.statSync(file);
    if (stat.size > MAX_BYTES) {
      continue;
    }
    try {
      const entries = await readArchive(file);
      const manBuf = entries.get("_MANIFEST");
      if (!manBuf) {
        throw new Error("no _MANIFEST");
      }
      sum.manifestSizes.min = Math.min(sum.manifestSizes.min, manBuf.length);
      sum.manifestSizes.max = Math.max(sum.manifestSizes.max, manBuf.length);
      sum.manifestSizes.sum += manBuf.length;
      sum.manifestSizes.count++;

      const decoded = decodeManifest(manBuf.toString("utf8"));
      sum.ok++;
      bucket(sum.byVersion, decoded.meta.versionRead).ok++;
      if (decoded.integrations.length > 0) {
        sum.withIntegrations++;
      }
      for (const r of decoded.records) {
        bucket(sum.byAction, r.action).ok++;
        bucket(sum.byType, r.type).ok++;
        bucket(sum.byOcd, r.ocd || "<absent>").ok++;
      }
    } catch (err) {
      sum.fail++;
      const reason = (/* SAFETY: asserted as Error. */ err as Error).message;
      failures.push({ file, reason });
      const versionMatch = reason.match(/version (\d+)/);
      if (versionMatch) {
        const b = bucket(sum.byVersion, parseInt(versionMatch[1], 10));
        b.fail++;
        b.firstFailure ??= `${path.basename(file)}: ${reason}`;
      }
    }
    processed++;
    if (processed % 200 === 0) {
      const elapsed = ((Date.now() - start) / 1000).toFixed(1);
      process.stdout.write(`  ...${processed} files (${elapsed}s)\n`);
    }
  }

  const elapsed = ((Date.now() - start) / 1000).toFixed(1);
  console.log("");
  console.log(`scanned ${sum.total} .dpk files in ${elapsed}s`);
  console.log(`parsed OK: ${sum.ok}    failed: ${sum.fail}`);
  console.log("");
  console.log("by manifest version:");
  for (const [v, b] of [...sum.byVersion.entries()].sort()) {
    console.log(`  v${v}: ok=${b.ok}  fail=${b.fail}${b.firstFailure ? `  e.g. ${b.firstFailure}` : ""}`);
  }
  console.log("");
  console.log("by action:");
  for (const [k, b] of [...sum.byAction.entries()].sort()) {
    console.log(`  ${k.padEnd(12)} ${b.ok}`);
  }
  console.log("");
  console.log("by type:");
  for (const [k, b] of [...sum.byType.entries()].sort()) {
    console.log(`  ${k.padEnd(12)} ${b.ok}`);
  }
  console.log("");
  console.log("by OCD:");
  for (const [k, b] of [...sum.byOcd.entries()].sort()) {
    console.log(`  ${k.padEnd(6)} ${b.ok}`);
  }
  console.log("");
  if (sum.manifestSizes.count > 0) {
    const avg = (sum.manifestSizes.sum / sum.manifestSizes.count).toFixed(0);
    console.log(`manifest size: min=${sum.manifestSizes.min}  max=${sum.manifestSizes.max}  avg=${avg}`);
  }
  console.log(`packs with integration records: ${sum.withIntegrations}`);

  if (failures.length > 0) {
    console.log("");
    console.log("first 10 failures:");
    for (const f of failures.slice(0, 10)) {
      console.log(`  ${path.basename(f.file)}  -  ${f.reason}`);
    }
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
