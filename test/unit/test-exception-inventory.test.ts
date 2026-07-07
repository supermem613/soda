import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildExceptionInventory } from "../../scripts/test-exception-inventory.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

function writeFile(root: string, rel: string, content: string): void {
  const fullPath = path.join(root, rel);
  fs.mkdirSync(path.dirname(fullPath), { recursive: true });
  fs.writeFileSync(fullPath, content, "utf8");
}

function itemByFile(inventory: ReturnType<typeof buildExceptionInventory>, file: string) {
  return inventory.items.find((item) => item.file === file);
}

describe("test exception inventory", () => {
  it("inventories interop files, guard allowlists, manifest routes, and stale allowlist entries", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-exception-inventory-"));
    try {
      const realInterop = `real-${"interop"}`;
      const childProcess = `child_${"process"}`;
      const realGitBackend = `Real${"GitBackend"}`;

      writeFile(root, "test/interop/real.test.ts", `import { runSd } from './support/${realInterop}.js';\n`);
      writeFile(root, "test/interop/support/real-interop.ts", `const { spawnSync } = require('node:${childProcess}');\n`);
      writeFile(root, "test/unit/no-spawn-bypass.test.ts", [
        "const ALLOW = new Set([",
        "  'test/interop/support/real-interop.ts',",
        "  'test/interop/stale.test.ts',",
        "]);",
        "const BACKEND_SETUP_ALLOW = new Set([",
        "  'test/support/testBackend.ts',",
        "]);",
      ].join("\n"));
      writeFile(root, "test/support/testBackend.ts", `import { ${realGitBackend} } from '../../src/platform/realGitBackend.js';\n`);
      writeFile(root, "test/pal-manifest.json", JSON.stringify({
        interop: ["test/interop/real.test.ts"],
        productionEntries: {
          "test/interop/real.test.ts": { classification: "smoke-ring" },
        },
      }));
      writeFile(root, "test/interop-migration-map.json", JSON.stringify({
        entries: [
          {
            file: "test/interop/real.test.ts",
            classification: "smoke-ring",
            coverage: { kind: "smoke-exemption" },
          },
        ],
      }));

      const inventory = buildExceptionInventory({ root });

      assert.ok(itemByFile(inventory, "test/interop/real.test.ts")?.categories.includes("interop-test-file"));
      assert.ok(itemByFile(inventory, "test/interop/real.test.ts")?.categories.includes("manifest-production-entry"));
      assert.ok(itemByFile(inventory, "test/interop/real.test.ts")?.categories.includes("smoke-exemption"));
      assert.ok(itemByFile(inventory, "test/interop/support/real-interop.ts")?.categories.includes("subprocess-allow-entry"));
      assert.ok(itemByFile(inventory, "test/support/testBackend.ts")?.categories.includes("backend-setup-allow-entry"));
      assert.equal(itemByFile(inventory, "test/interop/stale.test.ts")?.exists, false);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("keeps the checked-in exception inventory focused on leftover exception surfaces", () => {
    const inventory = buildExceptionInventory({ root: REPO_ROOT });

    assert.equal(inventory.summary.interopTestFiles, 0, "interop test files should stay eliminated");
    assert.equal(inventory.summary.subprocessAllowEntries, 0, "subprocess allowlist entries should stay eliminated");
    assert.equal(inventory.summary.backendSetupAllowEntries, 0, "backend setup allowlist entries should stay eliminated");
    assert.equal(inventory.summary.items, 0, "exception inventory should stay empty");
    assert.ok(
      inventory.items.every((item) =>
        item.categories.some((category) =>
          category === "interop-test-file"
          || category.includes("allow-entry")
          || category.includes("manifest")
          || category.includes("smoke")
          || category.includes("subprocess")
          || category.includes("backend")
          || category.includes("production")
          || category.includes("real-"),
        ),
      ),
      "inventory should not include ordinary memory-only tests",
    );
  });
});
