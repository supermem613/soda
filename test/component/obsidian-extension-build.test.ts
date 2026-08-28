import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";

function sourceRoot(cwd: string): string {
  const normalized = path.normalize(cwd);
  if (
    path.basename(normalized) === "compiled" &&
    path.basename(path.dirname(normalized)) === "test-results"
  ) {
    return path.dirname(path.dirname(normalized));
  }
  return normalized;
}

function sourceFiles(directory: string): string[] {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const entryPath = path.join(directory, entry.name);
    return entry.isDirectory() ? sourceFiles(entryPath) : [entryPath];
  });
}

function importSpecifiers(source: string): string[] {
  const specifiers: string[] = [];
  for (const match of source.matchAll(
    /\b(?:import|export)\s+(?:type\s+)?[^"'();]*?\s+from\s+["']([^"']+)["']/g,
  )) {
    if (match[1] !== undefined) {
      specifiers.push(match[1]);
    }
  }
  for (const match of source.matchAll(/\bimport\s*["']([^"']+)["']/g)) {
    if (match[1] !== undefined) {
      specifiers.push(match[1]);
    }
  }
  for (const match of source.matchAll(
    /\bimport\s*\(\s*["']([^"']+)["']\s*\)/g,
  )) {
    if (match[1] !== undefined) {
      specifiers.push(match[1]);
    }
  }
  return specifiers;
}

function isWithinPackage(packageRoot: string, candidate: string): boolean {
  const relative = path.relative(packageRoot, candidate);
  return (
    relative === "" ||
    (!path.isAbsolute(relative) &&
      relative !== ".." &&
      !relative.startsWith(`..${path.sep}`))
  );
}

function isSpawnOptionsContext(source: string, index: number): boolean {
  const calls = [
    ...source.matchAll(
      /\b(?:spawn|spawnSync|exec|execSync|execFile|execFileSync|fork)\s*\(/g,
    ),
  ];
  const call = calls.at(-1);
  if (call?.index === undefined || call.index > index) {
    return false;
  }
  return /\benv\s*:/.test(source.slice(call.index, index));
}

const ROOT_DIR = sourceRoot(process.cwd());
const EXT_DIR = path.join(ROOT_DIR, "extensions", "obsidian");
const EXT_SRC_DIR = path.join(EXT_DIR, "src");

test("Obsidian extension project covers source and tests", () => {
  const config = JSON.parse(
    fs.readFileSync(path.join(EXT_DIR, "tsconfig.json"), "utf8"),
  );
  assert.equal(config.compilerOptions.strict, true);
  assert.deepEqual(config.include, ["src/**/*.ts", "test/**/*.ts"]);
  assert.ok(fs.existsSync(path.join(EXT_SRC_DIR, "main.ts")));
  assert.ok(fs.existsSync(path.join(EXT_DIR, "test", "scheduler.test.ts")));
});

test("Obsidian package metadata stays aligned", () => {
  const packageJson = /* SAFETY: asserted as { version: string }. */ JSON.parse(
    fs.readFileSync(path.join(EXT_DIR, "package.json"), "utf8"),
  ) as { version: string };
  const manifest = /* SAFETY: asserted as { id: string; version: string; isDesktopOnly: boolean }. */ JSON.parse(
    fs.readFileSync(path.join(EXT_DIR, "manifest.json"), "utf8"),
  ) as { id: string; version: string; isDesktopOnly: boolean };

  assert.equal(manifest.id, "soda-for-obsidian");
  assert.equal(manifest.isDesktopOnly, true);
  assert.equal(manifest.version, packageJson.version);
});

test("Obsidian source stays within its package boundaries", () => {
  for (const filePath of sourceFiles(EXT_SRC_DIR)) {
    const source = fs.readFileSync(filePath, "utf8");
    for (const specifier of importSpecifiers(source)) {
      if (specifier.startsWith(".")) {
        assert.ok(
          isWithinPackage(EXT_DIR, path.resolve(path.dirname(filePath), specifier)),
          `${filePath} imports ${specifier} outside extensions/obsidian`,
        );
      }
      assert.ok(
        !/^(?:soda|@soda)(?:\/|$)/.test(specifier),
        `${filePath} imports soda-internal module ${specifier}`,
      );
    }
  }
});

test("Obsidian source does not read process.env outside spawn options", () => {
  for (const filePath of sourceFiles(EXT_SRC_DIR)) {
    const source = fs.readFileSync(filePath, "utf8");
    for (const match of source.matchAll(/\bprocess\.env\b/g)) {
      assert.ok(
        match.index !== undefined && isSpawnOptionsContext(source, match.index),
        `${filePath} reads process.env outside a spawn-options context`,
      );
    }
  }
});

test("Obsidian commands use one coordinator and completion-based schedules", () => {
  const main = fs.readFileSync(path.join(EXT_SRC_DIR, "main.ts"), "utf8");
  for (const [id, name] of [
    ["soda-obsidian:submit-now", "Submit now"],
    ["soda-obsidian:sync-now", "Sync now"],
    ["soda-obsidian:run-diagnostics", "Run diagnostics"],
  ]) {
    assert.match(main, new RegExp(`id:\\s*["']${id}["'][\\s\\S]*name:\\s*["']${name}["']`));
  }
  assert.equal((main.match(/createCoordinator[(]/g) ?? []).length, 1);
  assert.equal((main.match(/createAutomationScheduler[(]/g) ?? []).length, 1);
  assert.doesNotMatch(main, /[.]submit[ \t]*[(]|[.]sync[ \t]*[(]/);
  assert.match(main, /coordinator[?]?[.]dispose[(][)]/);
  assert.match(main, /scheduler[?]?[.]dispose[(][)]/);
  assert.match(main, /new Notice[(].*started/);
  assert.match(main, /lastSyncSuccess/);
  assert.doesNotMatch(main, /lastSubmitSuccess/);
  assert.match(main, /pause:\s*this\.coordinator\?\.\pauseSnapshot\(\)/);
  assert.match(main, /saveData[(]data[)]/);

  const settings = fs.readFileSync(path.join(EXT_SRC_DIR, "ui", "settingsTab.ts"), "utf8");
  assert.match(settings, /sdPath/);
  assert.match(settings, /submitDescription/);
  assert.match(settings, /syncIntervalMinutes/);
  assert.doesNotMatch(settings, /submitIntervalMinutes/);
  assert.doesNotMatch(settings, /observeOnly/);

  const statusView = fs.readFileSync(
    path.join(EXT_SRC_DIR, "ui", "statusView.ts"),
    "utf8",
  );
  assert.match(statusView, /formatRelativeDue/);
  assert.match(statusView, /Soda · sync/);
  assert.match(statusView, /nextSyncAt/);
  assert.match(statusView, /pause\?: PauseSnapshot/);
  assert.match(statusView, /dblclick/);
  assert.match(statusView, /"Soda · sync paused"/);
  assert.match(statusView, /action:\s*["']Resume sync["']/);
  assert.match(statusView, /Soda · sync blocked/);
  assert.match(statusView, /action:\s*["']Retry sync["']/);
  assert.doesNotMatch(statusView, /nextSubmitAt|submitPause|syncPause/);
  assert.doesNotMatch(statusView, /presented\.submit|addAction\(\s*["']submit/);
  assert.match(statusView, /status\.pause\?\.detail \?\? status\.outcome/);
  assert.match(statusView, /this\.root\.append\(summary\)/);

  for (const filePath of [
    path.join(EXT_SRC_DIR, "main.ts"),
    ...sourceFiles(path.join(EXT_SRC_DIR, "ui")),
  ]) {
    const source = fs.readFileSync(filePath, "utf8");
    assert.equal(
      source.includes(`${["node"].join("")}:${["child", "process"].join("_")}`),
      false,
    );
  }
});
