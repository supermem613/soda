import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

describe("package scripts", () => {
  it("keeps CI on the build plus precompiled suite contract", () => {
    // Local `npm test` stays on the source runner (no prepare). Full CI pays
    // prepare-tests once so 449 files do not cold-load through tsx (~9 min measured).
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

  it("uses the source runner for the main test script", () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };
    assert.match(pkg.scripts?.test ?? "", /\bnode test\/run\.mjs\b/);
    assert.equal(
      /\btest-results\/compiled\/test\/run\.mjs\b/.test(pkg.scripts?.test ?? ""),
      false,
      "main test script must not require the compiled mirror",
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
