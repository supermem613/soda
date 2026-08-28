import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { getRepositoryRoot } from "../support/repoRoot.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");
const LIVE_ROOT = getRepositoryRoot(import.meta.url);

describe("package scripts", () => {
  it("keeps CI on the build plus precompiled suite contract", () => {
    // Local npm test and full CI both prepare once, then run the precompiled
    // suite so files do not cold-load through tsx (~9 min measured historically).
    const pkg = /* SAFETY: asserted as { scripts?: Record<string, string>; }. */ JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    const ci = pkg.scripts?.ci ?? "";
    assert.match(ci, /\bnpm run build\b/);
    assert.match(ci, /\bnpm run prepare-tests\b/);
    assert.match(ci, /\btest-results\/compiled\/test\/run\.mjs\b/);
    assert.match(ci, /--precompiled(?:\s|$)/);
  });

  it("keeps GitHub Actions on the npm run ci ship gate", () => {
    // Guards the historic main failure where package.json moved `npm test` to
    // the source runner while .github/workflows/ci.yml still ran `npm run test`
    // on Node 22 Windows and crashed before any suite file executed.
    const workflow = fs.readFileSync(path.join(REPO_ROOT, ".github", "workflows", "ci.yml"), "utf8");
    assert.match(workflow, /^\s*-\s*run:\s*npm run ci\s*$/m);
    assert.doesNotMatch(workflow, /^\s*-\s*run:\s*npm run test\s*$/m);
    assert.doesNotMatch(workflow, /^\s*-\s*run:\s*npm run build\s*$/m);
  });

  it("uses the precompiled runner for the main test script", () => {
    const pkg = /* SAFETY: asserted as { scripts?: Record<string, string>; }. */ JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };
    const test = pkg.scripts?.test ?? "";
    assert.match(test, /\bnpm run prepare-tests\b/);
    assert.match(test, /\btest-results\/compiled\/test\/run\.mjs\b/);
    assert.match(test, /--precompiled(?:\s|$)/);
    assert.equal(
      /\bnode test\/run\.mjs\b/.test(test),
      false,
      "main test script must not stay on the source+tsx runner",
    );
  });

  it("keeps the normal public scripts", () => {
    const pkg = /* SAFETY: asserted as { scripts?: Record<string, string>; }. */ JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    for (const scriptName of ["build", "lint", "clean", "prepack", "update-goldens"] as const) {
      assert.ok(pkg.scripts?.[scriptName], `expected ${scriptName} script to exist`);
    }
  });

  it("includes a contracts script that targets the contracts suite", () => {
    const pkg = /* SAFETY: asserted as { scripts?: Record<string, string>; }. */ JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    const contractsScript = pkg.scripts?.["test:contracts"] ?? "";

    assert.ok(contractsScript, "expected test:contracts script to exist");
    assert.match(contractsScript, /\bnpm run prepare-tests\b/);
    assert.match(contractsScript, /\btest-results\/compiled\/test\/run\.mjs\b/);
    assert.match(contractsScript, /--precompiled(?:\s|$)/);
    assert.match(contractsScript, /\btest\/contracts\b/);
  });

  it("keeps public scripts off backend-routing knobs", () => {
    const pkg = /* SAFETY: asserted as { scripts?: Record<string, string>; }. */ JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };
    const offenders = Object.entries(pkg.scripts ?? {})
      .filter(([, command]) => /(?:^|\s)--(?:mode|pal)(?:[=\s]|$)|\btest:prod\b|\btest\/\*\*\/\*\.test\.ts\b/.test(command))
      .map(([name]) => name)
      .sort();

    assert.deepEqual(offenders, [], `test backend routing stays inside test/run.mjs: ${offenders.join(", ")}`);
  });

  it("uses oxlint as the lint gate without eslint", () => {
    const pkg = /* SAFETY: asserted as { scripts?: Record<string, string>; devDependencies?: Record<string, string>; }. */ JSON.parse(fs.readFileSync(path.join(LIVE_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
      devDependencies?: Record<string, string>;
    };
    const lint = pkg.scripts?.lint ?? "";
    const lintOxlint = pkg.scripts?.["lint:oxlint"] ?? "";
    const configPath = path.join(LIVE_ROOT, "oxlint.config.ts");
    const config = fs.existsSync(configPath) ? fs.readFileSync(configPath, "utf8") : "";
    const eslintConfigPath = path.join(LIVE_ROOT, "eslint.config.js");

    assert.equal(pkg.scripts?.["lint:eslint"], undefined);
    assert.doesNotMatch(lint, /\beslint\b/);
    assert.match(lintOxlint, /\boxlint\b/);
    assert.match(lintOxlint, /\bsrc\//);
    assert.match(lintOxlint, /\btest\//);
    assert.match(lintOxlint, /\bscripts\//);
    assert.match(lint, /\bnpm run lint:oxlint\b/);
    assert.match(lint, /\btsc --noEmit\b/);
    assert.match(lint, /\btsc --noEmit -p test\/tsconfig\.json\b/);
    assert.ok(pkg.devDependencies?.oxlint, "expected oxlint in devDependencies");
    assert.ok(pkg.devDependencies?.["@oxlint/plugins"], "expected @oxlint/plugins in devDependencies");
    assert.equal(pkg.devDependencies?.eslint, undefined);
    assert.equal(pkg.devDependencies?.["@eslint/js"], undefined);
    assert.equal(pkg.devDependencies?.["typescript-eslint"], undefined);
    assert.equal(pkg.devDependencies?.globals, undefined);
    assert.equal(fs.existsSync(eslintConfigPath), false, "eslint.config.js must be removed");
    assert.equal(fs.existsSync(configPath), true, "expected oxlint.config.ts at repo root");
    assert.match(config, /\bdist\b/);
    assert.match(config, /\bnode_modules\b/);
    assert.match(config, /tools\/oxlint/);
    assert.match(config, /\bcurly\b/);
    assert.match(config, /no-unused-vars/);

    const run = spawnSync("npm", ["run", "lint:oxlint"], {
      cwd: LIVE_ROOT,
      encoding: "utf8",
      shell: process.platform === "win32",
      maxBuffer: 32 * 1024 * 1024,
    });
    const tail = `${run.stdout}\n${run.stderr}`.slice(-500);
    assert.equal(run.status, 0, `lint:oxlint must exit 0 (error=${String(run.error)}):\n${tail}`);
  });
});
