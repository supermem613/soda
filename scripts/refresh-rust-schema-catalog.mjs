import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildSchema } from "../dist/registry.js";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const target = path.join(root, "rust", "src", "schema_catalog.json");
const { cliVersion, ...catalog } = buildSchema("generated");
void cliVersion;
const expected = `${JSON.stringify(catalog, null, 2)}\n`;

if (process.argv.includes("--check")) {
  const actual = fs.readFileSync(target, "utf8");
  if (actual !== expected) {
    console.error("rust/src/schema_catalog.json is stale. Run npm run refresh:rust-schema.");
    process.exitCode = 1;
  }
} else {
  fs.writeFileSync(target, expected);
}
