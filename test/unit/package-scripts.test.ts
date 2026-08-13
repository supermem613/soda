import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

describe("package scripts", () => {
  it("keeps CI on the build plus precompiled suite contract", () => {
    // Local npm test and full CI both prepare once, then run the precompiled
    // suite so files do not cold-load through tsx (~9 min measured historically).
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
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
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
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
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    for (const scriptName of ["build", "lint", "clean", "prepack", "update-goldens"] as const) {
      assert.ok(pkg.scripts?.[scriptName], `expected ${scriptName} script to exist`);
    }
  });

  it("includes a contracts script that targets the contracts suite", () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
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
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };
    const offenders = Object.entries(pkg.scripts ?? {})
      .filter(([, command]) => /(?:^|\s)--(?:mode|pal)(?:[=\s]|$)|\btest:prod\b|\btest\/\*\*\/\*\.test\.ts\b/.test(command))
      .map(([name]) => name)
      .sort();

    assert.deepEqual(offenders, [], `test backend routing stays inside test/run.mjs: ${offenders.join(", ")}`);
  });
});
