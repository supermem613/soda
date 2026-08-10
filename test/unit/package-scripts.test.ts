import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

describe("package scripts", () => {
  it("keeps CI on the build plus test contract", () => {
    // Guards the GitHub Actions failure where CI ran tests from a clean checkout
    // without dist/cli.js. CI must build before the full suite. The public
    // `npm run test` path re-enters pretest (build:src again); the optimized
    // form runs prepare-tests once then the same precompiled runner directly.
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    const ci = pkg.scripts?.ci ?? "";
    assert.match(ci, /\bnpm run build\b/);
    const usesPublicTest = /\bnpm run test\b/.test(ci);
    const usesPrecompiledDirect =
      /\bnpm run prepare-tests\b/.test(ci) &&
      /\btest-results\/compiled\/test\/run\.mjs\b/.test(ci);
    assert.ok(
      usesPublicTest || usesPrecompiledDirect,
      `ci must run the full suite after build; got: ${ci}`,
    );
  });

  it("uses the compiled runner for the main test script", () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };
    assert.match(pkg.scripts?.test ?? "", /\btest-results\/compiled\/test\/run\.mjs\b/);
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
    assert.match(contractsScript, /\btest\/run\.mjs\b/);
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
