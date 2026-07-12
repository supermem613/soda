#!/usr/bin/env node
// Regenerate the git->sd coverage matrix in docs/GIT-COVERAGE.md from the
// gitEquivalence manifest in src/registry.ts. Run after changing the manifest.
// Pass --check to verify the committed region is current without writing.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { renderGitCoverage } from "../dist/registry.js";

const BEGIN = "<!-- BEGIN GENERATED git-coverage -->";
const END = "<!-- END GENERATED git-coverage -->";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const docPath = path.join(repoRoot, "docs", "GIT-COVERAGE.md");
const checkOnly = process.argv.includes("--check");

function fail(error, hint) {
  process.stdout.write(`${JSON.stringify({ ok: false, command: "generate-git-coverage", error, hint })}\n`);
  process.exit(1);
}

const doc = readFileSync(docPath, "utf8");
const start = doc.indexOf(BEGIN);
const end = doc.indexOf(END);
if (start === -1 || end === -1 || end < start) {
  fail("MISSING_MARKERS", `docs/GIT-COVERAGE.md must contain the ${BEGIN} / ${END} region.`);
}

const rendered = renderGitCoverage();
const current = doc.slice(start, end + END.length);

if (current === rendered) {
  process.stdout.write(`${JSON.stringify({ ok: true, command: "generate-git-coverage", data: { changed: false } })}\n`);
  process.exit(0);
}

if (checkOnly) {
  fail("STALE_REGION", "Run `node scripts/generate-git-coverage.mjs` to regenerate docs/GIT-COVERAGE.md.");
}

const next = doc.slice(0, start) + rendered + doc.slice(end + END.length);
writeFileSync(docPath, next, "utf8");
process.stdout.write(`${JSON.stringify({ ok: true, command: "generate-git-coverage", data: { changed: true, file: "docs/GIT-COVERAGE.md" } })}\n`);
