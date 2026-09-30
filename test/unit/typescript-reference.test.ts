import assert from "node:assert/strict";
import path from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { runNodeSync } from "../support/childProcess.js";

const repoRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../../..",
);

test("TypeScript reference manifest is fresh", () => {
  const result = runNodeSync(
    ["scripts/refresh-typescript-reference.mjs", "--check"],
    repoRoot,
  );

  assert.equal(
    result.status,
    0,
    result.stderr.trim() || result.stdout.trim(),
  );
});
