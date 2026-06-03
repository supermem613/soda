import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

describe("package scripts", () => {
  it("builds dist before npm test runs e2e scenarios", () => {
    // Guards the GitHub Actions failure where CI ran `npm test` from a clean
    // checkout without dist/cli.js. Local runs had stale dist, hiding the bug.
    const pkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, "package.json"), "utf8")) as {
      scripts?: Record<string, string>;
    };

    assert.match(pkg.scripts?.pretest ?? "", /\bnpm run build\b/);
  });
});
