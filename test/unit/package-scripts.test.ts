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
    // without dist/cli.js. CI must build before running the full test script.
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    assert.match(pkg.scripts?.ci ?? "", /\bnpm run build\b/);
    assert.match(pkg.scripts?.ci ?? "", /\bnpm run test\b/);
    const removedCiTestScript = ["test", "ci"].join(":");
    assert.equal(pkg.scripts?.[removedCiTestScript], undefined);
    assert.match(pkg.scripts?.test ?? "", /\btest-results\/compiled\/test\/run\.mjs\b/);
  });

  it("keeps the remaining relevant scripts", () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    const prodScript = pkg.scripts?.["test:prod"] ?? "";

    assert.ok(prodScript, "expected test:prod script to exist");
    assert.match(prodScript, /\btest\/run\.mjs\b/);
    assert.match(prodScript, /--mode\s+prod\b/);

    const removedInteropScript = ["test", "interop"].join(":");
    const removedInventoryScript = [removedInteropScript, "inventory"].join(":");
    assert.equal(pkg.scripts?.[removedInteropScript], undefined);
    assert.equal(pkg.scripts?.[removedInventoryScript], undefined);
  });

  it("includes a contracts script that targets the contracts suite", () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    const contractsScript = pkg.scripts?.["test:contracts"] ?? "";

    assert.ok(contractsScript, "expected test:contracts script to exist");
    assert.match(contractsScript, /\btest\/run\.mjs\b/);
    assert.match(contractsScript, /--mode\s+ci\b/);
    assert.match(contractsScript, /test\/contracts/);
  });

  it("includes an exception inventory script for leftover test exceptions", () => {
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    const inventoryScript = pkg.scripts?.["test:exception:inventory"] ?? "";

    assert.ok(inventoryScript, "expected test:exception:inventory script to exist");
    assert.match(inventoryScript, /node\s+scripts\/test-exception-inventory\.mjs\b/);
    assert.match(inventoryScript, /--root\s+\./);
    assert.match(inventoryScript, /--out\s+test-results\/test-exception-inventory\.json\b/);
  });
});
