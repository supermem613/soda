import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

function normalizePath(value) {
  if (typeof value !== "string") {
    return "";
  }
  return value.split("\\").join("/").trim();
}

function normalizeRoute(value) {
  if (value == null || value === "") {
    return null;
  }
  const textual = String(value).trim().toLowerCase();
  if (["prod", "production", "production-pal", "production-route"].includes(textual)) {
    return "production";
  }
  if (["memory", "mem", "memory-pal", "memory-route"].includes(textual)) {
    return "memory";
  }
  if (["unknown", "n/a", "none", "null", "undefined"].includes(textual)) {
    return null;
  }
  return textual;
}

function asNumber(value) {
  const numeric = Number(value);
  return Number.isFinite(numeric) ? numeric : null;
}

function readJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, "utf8"));
}

function readManifestEntries(manifest) {
  if (Array.isArray(manifest)) {
    return manifest;
  }
  if (!manifest || typeof manifest !== "object") {
    return [];
  }
  for (const key of ["interop", "files", "entries", "tests"]) {
    if (Array.isArray(manifest[key])) {
      return manifest[key];
    }
  }
  return [];
}

function normalizeManifestEntry(entry) {
  if (typeof entry === "string") {
    return { file: normalizePath(entry) };
  }
  if (!entry || typeof entry !== "object") {
    return null;
  }
  const file = entry.file ?? entry.path ?? entry.testFile ?? entry.target ?? entry.name ?? entry.source;
  if (file == null || file === "") {
    return null;
  }
  return {
    file: normalizePath(String(file)),
    currentRoute: normalizeRoute(entry.currentRoute ?? entry.route ?? entry.pal ?? entry.current ?? "production"),
    destination: normalizeRoute(entry.destination ?? entry.targetRoute ?? entry.target ?? entry.nextRoute ?? "memory"),
    reason: entry.reason ?? entry.explanation ?? entry.note ?? null,
    notes: entry.notes ?? entry.details ?? entry.summary ?? null,
  };
}

function readReportEntries(report) {
  if (Array.isArray(report)) {
    return report.flatMap(readReportEntries);
  }
  if (!report || typeof report !== "object") {
    return [];
  }
  for (const key of ["files", "results", "tests", "entries", "items", "data"]) {
    if (Array.isArray(report[key])) {
      return report[key].flatMap(readReportEntries);
    }
  }
  const normalized = normalizeReportEntry(report);
  return normalized ? [normalized] : [];
}

function normalizeReportEntry(entry) {
  if (typeof entry === "string") {
    return { file: normalizePath(entry) };
  }
  if (!entry || typeof entry !== "object") {
    return null;
  }
  const file = entry.file ?? entry.path ?? entry.testFile ?? entry.target ?? entry.name ?? entry.source;
  if (file == null || file === "") {
    return null;
  }
  return {
    file: normalizePath(String(file)),
    runtime: normalizeRoute(entry.runtime ?? entry.pal ?? entry.route ?? entry.currentRoute ?? entry.environment),
    currentRoute: normalizeRoute(entry.currentRoute ?? entry.route ?? entry.pal ?? entry.runtime ?? entry.environment ?? "production"),
    destination: normalizeRoute(entry.destination ?? entry.targetRoute ?? entry.target ?? entry.nextRoute ?? "memory"),
    reason: entry.reason ?? entry.explanation ?? entry.note ?? null,
    notes: entry.notes ?? entry.details ?? entry.summary ?? null,
    order: asNumber(entry.order ?? entry.sortIndex ?? entry.index ?? entry.position ?? entry.sequence),
  };
}

export function buildInventory(manifestPath, reportPath = null) {
  const manifestData = readJson(manifestPath);
  const manifestEntries = readManifestEntries(manifestData)
    .map(normalizeManifestEntry)
    .filter(Boolean);

  const seen = new Set();
  const uniqueManifestEntries = [];
  for (const entry of manifestEntries) {
    if (seen.has(entry.file)) {
      continue;
    }
    seen.add(entry.file);
    uniqueManifestEntries.push(entry);
  }

  const reportData = reportPath ? readJson(reportPath) : null;
  const reportEntries = readReportEntries(reportData ?? []);
  const reportByFile = new Map();
  for (const entry of reportEntries) {
    if (!entry || !entry.file) {
      continue;
    }
    const existing = reportByFile.get(entry.file);
    reportByFile.set(entry.file, existing ? { ...existing, ...entry } : entry);
  }

  const inventory = uniqueManifestEntries.map((entry) => {
    const reportEntry = reportByFile.get(entry.file) ?? {};
    return {
      file: entry.file,
      runtime: reportEntry.runtime ?? null,
      currentRoute: reportEntry.currentRoute ?? entry.currentRoute ?? "production",
      destination: reportEntry.destination ?? entry.destination ?? "memory",
      reason: reportEntry.reason ?? entry.reason ?? "manifest-listed interop entry",
      notes: reportEntry.notes ?? entry.notes ?? (reportEntry.runtime ? "runner report metadata" : ""),
    };
  });

  inventory.sort((left, right) => {
    const leftOrder = reportByFile.get(left.file)?.order ?? Number.MAX_SAFE_INTEGER;
    const rightOrder = reportByFile.get(right.file)?.order ?? Number.MAX_SAFE_INTEGER;
    if (leftOrder !== rightOrder) {
      return leftOrder - rightOrder;
    }
    return left.file.localeCompare(right.file);
  });

  return inventory;
}

export function formatInventory(inventory) {
  return `${JSON.stringify(inventory, null, 2)}\n`;
}

function parseArgs(argv) {
  const options = { manifest: null, report: null, out: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--manifest") {
      options.manifest = argv[index + 1] ?? null;
      index += 1;
      continue;
    }
    if (arg === "--report") {
      options.report = argv[index + 1] ?? null;
      index += 1;
      continue;
    }
    if (arg === "--out") {
      options.out = argv[index + 1] ?? null;
      index += 1;
      continue;
    }
    if (arg.startsWith("--manifest=")) {
      options.manifest = arg.slice("--manifest=".length);
      continue;
    }
    if (arg.startsWith("--report=")) {
      options.report = arg.slice("--report=".length);
      continue;
    }
    if (arg.startsWith("--out=")) {
      options.out = arg.slice("--out=".length);
      continue;
    }
    throw new Error(`Unknown argument: ${arg}`);
  }
  if (!options.manifest) {
    throw new Error("Missing required --manifest");
  }
  return options;
}

export function main(argv = process.argv.slice(2)) {
  const options = parseArgs(argv);
  const inventory = buildInventory(options.manifest, options.report);
  const output = formatInventory(inventory);
  if (options.out) {
    const outputDirectory = path.dirname(options.out);
    fs.mkdirSync(outputDirectory, { recursive: true });
    fs.writeFileSync(options.out, output, "utf8");
  } else {
    process.stdout.write(output);
  }
  return 0;
}

function isMain() {
  if (!process.argv[1]) {
    return false;
  }
  try {
    return import.meta.url === pathToFileURL(process.argv[1]).href;
  } catch {
    return false;
  }
}

if (isMain()) {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
