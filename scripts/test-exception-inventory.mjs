import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const DEFAULT_MANIFEST = "test/pal-manifest.json";
const DEFAULT_MIGRATION_MAP = "test/interop-migration-map.json";
const DEFAULT_GUARD = "test/unit/no-spawn-bypass.test.ts";
const PATTERN_SCAN_EXCLUDE = new Set([
  "test/unit/no-spawn-bypass.test.ts",
  "test/unit/test-exception-inventory.test.ts",
]);

const subprocessPatterns = [
  { category: "subprocess-primitive", label: "child_process", regex: /child_process/ },
  { category: "subprocess-primitive", label: "node:cluster", regex: /node:cluster/ },
  { category: "subprocess-primitive", label: "node:worker_threads", regex: /node:worker_threads/ },
  { category: "subprocess-primitive", label: "cluster-import", regex: /from\s+["']cluster["']/ },
  { category: "subprocess-primitive", label: "worker_threads-import", regex: /from\s+["']worker_threads["']/ },
  { category: "subprocess-primitive", label: "cluster-require", regex: /require\(["']cluster["']\)/ },
  { category: "subprocess-primitive", label: "worker_threads-require", regex: /require\(["']worker_threads["']\)/ },
  { category: "subprocess-primitive", label: "cross-spawn", regex: /cross-spawn/ },
  { category: "subprocess-primitive", label: "execa", regex: /execa/ },
  { category: "subprocess-primitive", label: "node-pty", regex: /node-pty/ },
];

const backendSetupPatterns = [
  { category: "backend-setup-token", label: "RealGitBackend", regex: /RealGitBackend/ },
  { category: "backend-setup-token", label: "installRealGitBackend", regex: /installRealGitBackend/ },
  { category: "backend-setup-token", label: "setGitBackend", regex: /setGitBackend/ },
  { category: "backend-setup-token", label: "withTemporaryGitBackend", regex: /withTemporaryGitBackend/ },
  { category: "backend-setup-token", label: "withNoGitBackend", regex: /withNoGitBackend/ },
];

const exceptionPatterns = [
  { category: "production-pal-guard", label: "SODA_TEST_PAL production guard", regex: /SODA_TEST_PAL\s*={2,3}\s*["']production["']/ },
  { category: "real-interop-import", label: "real interop support", regex: /real-interop(?:\.js)?/ },
  { category: "real-process-helper", label: "runProcess helper", regex: /\brunProcess\b/ },
  { category: "real-git-helper", label: "runGitTrusted helper", regex: /\brunGitTrusted\b/ },
];

function normalizePath(value) {
  return String(value ?? "").split("\\").join("/").replace(/^\.\//, "");
}

function readJson(filePath, fallback) {
  try {
    return JSON.parse(fs.readFileSync(filePath, "utf8"));
  } catch (error) {
    if (error && error.code === "ENOENT") {
      return fallback;
    }
    throw error;
  }
}

function fileExists(root, rel) {
  return fs.existsSync(path.join(root, rel));
}

function walk(root, rel = "") {
  const abs = path.join(root, rel);
  if (!fs.existsSync(abs)) {
    return [];
  }
  const entries = fs.readdirSync(abs, { withFileTypes: true });
  const out = [];
  for (const entry of entries) {
    if (entry.name === "node_modules" || entry.name === "dist" || entry.name === "test-results" || entry.name === ".sd") {
      continue;
    }
    const childRel = rel ? `${rel}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      out.push(...walk(root, childRel));
    } else if (entry.isFile() && /\.(ts|mjs)$/.test(entry.name)) {
      out.push(normalizePath(childRel));
    }
  }
  return out.sort();
}

function parseStringSet(source, setName) {
  const setStart = source.indexOf(`const ${setName} = new Set([`);
  if (setStart < 0) {
    return [];
  }
  const bodyStart = source.indexOf("[", setStart);
  const bodyEnd = source.indexOf("]);", bodyStart);
  if (bodyStart < 0 || bodyEnd < 0) {
    return [];
  }
  const body = source.slice(bodyStart + 1, bodyEnd);
  return [...body.matchAll(/["']([^"']+)["']/g)].map((match) => normalizePath(match[1]));
}

function addCategory(map, file, category, source, detail = null) {
  const normalized = normalizePath(file);
  if (!normalized) {
    return;
  }
  const current = map.get(normalized) ?? { file: normalized, categories: [], sources: [], details: [] };
  if (!current.categories.includes(category)) {
    current.categories.push(category);
  }
  current.sources.push(source);
  if (detail) {
    current.details.push(detail);
  }
  map.set(normalized, current);
}

function addManifestEntries(map, manifest) {
  for (const file of manifest.interop ?? []) {
    addCategory(map, file, "manifest-interop-production", "test/pal-manifest.json interop");
  }
  for (const file of Object.keys(manifest.productionEntries ?? {})) {
    addCategory(map, file, "manifest-production-entry", "test/pal-manifest.json productionEntries");
  }
  for (const file of Object.keys(manifest.memoryEntries ?? {})) {
    addCategory(map, file, "manifest-memory-entry", "test/pal-manifest.json memoryEntries");
  }
}

function addMigrationEntries(map, migrationMap) {
  for (const entry of migrationMap.entries ?? []) {
    if (!entry || typeof entry !== "object" || !entry.file) {
      continue;
    }
    if (entry.classification === "smoke-ring") {
      addCategory(map, entry.file, "migration-smoke-ring", "test/interop-migration-map.json entries");
    }
    if (entry.coverage?.kind === "smoke-exemption") {
      addCategory(map, entry.file, "smoke-exemption", "test/interop-migration-map.json coverage");
    }
  }
}

function addGuardAllowEntries(map, root, guardPath) {
  const guardSource = fs.readFileSync(path.join(root, guardPath), "utf8");
  for (const file of parseStringSet(guardSource, "ALLOW")) {
    addCategory(map, file, "subprocess-allow-entry", `${guardPath} ALLOW`);
  }
  for (const file of parseStringSet(guardSource, "BACKEND_SETUP_ALLOW")) {
    addCategory(map, file, "backend-setup-allow-entry", `${guardPath} BACKEND_SETUP_ALLOW`);
  }
}

function addPatternMatches(map, root, files) {
  for (const file of files) {
    if (PATTERN_SCAN_EXCLUDE.has(file)) {
      continue;
    }
    const source = fs.readFileSync(path.join(root, file), "utf8");
    for (const pattern of [...subprocessPatterns, ...backendSetupPatterns, ...exceptionPatterns]) {
      if (pattern.regex.test(source)) {
        addCategory(map, file, pattern.category, pattern.label);
      }
    }
  }
}

export function buildExceptionInventory(options) {
  const root = path.resolve(options.root ?? ".");
  const manifestPath = normalizePath(options.manifest ?? DEFAULT_MANIFEST);
  const migrationMapPath = normalizePath(options.migrationMap ?? DEFAULT_MIGRATION_MAP);
  const guardPath = normalizePath(options.guard ?? DEFAULT_GUARD);
  const manifest = readJson(path.join(root, manifestPath), {});
  const migrationMap = readJson(path.join(root, migrationMapPath), {});
  const map = new Map();

  for (const file of walk(root, "test/interop").filter((entry) => entry.endsWith(".test.ts"))) {
    addCategory(map, file, "interop-test-file", "test/interop filesystem");
  }

  addManifestEntries(map, manifest);
  addMigrationEntries(map, migrationMap);
  addGuardAllowEntries(map, root, guardPath);
  addPatternMatches(map, root, walk(root, "test").filter((file) => file.endsWith(".test.ts")));

  const items = [...map.values()]
    .map((item) => ({
      ...item,
      exists: fileExists(root, item.file),
      categories: [...item.categories].sort(),
      sources: [...new Set(item.sources)].sort(),
      details: [...new Set(item.details)].sort(),
    }))
    .sort((left, right) => left.file.localeCompare(right.file));

  const staleEntries = items.filter((item) => !item.exists);
  return {
    schemaVersion: 1,
    root,
    policy: "Inventory every remaining interop file and every explicit subprocess, backend setup, production routing, or smoke exemption surface. Memory-only scenarios and ordinary contract tests stay out unless they carry one of those exceptions.",
    summary: {
      items: items.length,
      existingItems: items.length - staleEntries.length,
      staleItems: staleEntries.length,
      interopTestFiles: items.filter((item) => item.categories.includes("interop-test-file")).length,
      manifestProductionEntries: items.filter((item) => item.categories.includes("manifest-production-entry")).length,
      smokeExemptions: items.filter((item) => item.categories.includes("smoke-exemption")).length,
      subprocessAllowEntries: items.filter((item) => item.categories.includes("subprocess-allow-entry")).length,
      backendSetupAllowEntries: items.filter((item) => item.categories.includes("backend-setup-allow-entry")).length,
    },
    items,
  };
}

export function formatInventory(inventory) {
  return `${JSON.stringify(inventory, null, 2)}\n`;
}

function parseArgs(argv) {
  const options = { root: ".", manifest: DEFAULT_MANIFEST, migrationMap: DEFAULT_MIGRATION_MAP, guard: DEFAULT_GUARD, out: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const next = () => argv[++index] ?? null;
    if (arg === "--root") {
      options.root = next();
    } else if (arg === "--manifest") {
      options.manifest = next();
    } else if (arg === "--migration-map") {
      options.migrationMap = next();
    } else if (arg === "--guard") {
      options.guard = next();
    } else if (arg === "--out") {
      options.out = next();
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

export function main(argv = process.argv.slice(2)) {
  const options = parseArgs(argv);
  const inventory = buildExceptionInventory(options);
  const output = formatInventory(inventory);
  if (options.out) {
    fs.mkdirSync(path.dirname(options.out), { recursive: true });
    fs.writeFileSync(options.out, output, "utf8");
  } else {
    process.stdout.write(output);
  }
  return 0;
}

function isMain() {
  return process.argv[1] ? import.meta.url === pathToFileURL(process.argv[1]).href : false;
}

if (isMain()) {
  try {
    process.exitCode = main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
