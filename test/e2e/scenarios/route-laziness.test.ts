// Every sd command lives behind a route module that the dispatcher loads on
// demand. The leanness contract is that importing a route pulls in only its own
// scaffolding: the command modules, and the chunk / merge / diff engines they
// carry, must load lazily when their command actually runs. This guards all
// routes at once so no future edit can reintroduce a top-level
// `import ... from "../commands/..."` and tax startup for every command in the
// route. It measures the real module graph a route import compiles via Node's
// built-in V8 coverage.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..", "..");
const DIST_ROUTES = path.join(REPO_ROOT, "dist", "cli-routes");
const ROUTES = ["artifacts", "change", "history", "meta", "repo", "sidequest", "worktree"];
const distBuilt = fs.existsSync(path.join(DIST_ROUTES, "worktree.js"));

/** Spawn a child that only imports `routeFile`, return its `dist/` module set. */
function distModulesLoadedByImporting(routeFile: string): Set<string> {
  const covDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-route-cov-")));
  const importer = path.join(covDir, "import-route.mjs");
  fs.writeFileSync(importer, "await import(process.argv[2]);\n");
  try {
    const res = spawnSync(process.execPath, [importer, pathToFileURL(routeFile).href], {
      encoding: "utf8",
      env: { ...process.env, NODE_V8_COVERAGE: covDir },
    });
    assert.equal(res.status, 0, res.stderr);

    const loaded = new Set<string>();
    for (const file of fs.readdirSync(covDir)) {
      if (!file.endsWith(".json")) {
        continue;
      }
      const cov = JSON.parse(fs.readFileSync(path.join(covDir, file), "utf8")) as {
        result?: Array<{ url?: string }>;
      };
      for (const entry of cov.result ?? []) {
        const url = entry.url ?? "";
        if (url.includes("/dist/")) {
          loaded.add(url.replace(/^file:\/\/\/?/, "").replace(/.*\/dist\//, "dist/"));
        }
      }
    }
    return loaded;
  } finally {
    fs.rmSync(covDir, { recursive: true, force: true });
  }
}

describe("cli route modules load their commands lazily", () => {
  for (const route of ROUTES) {
    it(`importing the ${route} route pulls in no command module`, { skip: !distBuilt }, () => {
      const loaded = distModulesLoadedByImporting(path.join(DIST_ROUTES, `${route}.js`));
      // The route module itself loaded: otherwise the emptiness check below
      // would pass for the wrong reason.
      assert.ok(
        loaded.has(`dist/cli-routes/${route}.js`),
        `expected the ${route} route module itself to load`,
      );

      const commandModules = [...loaded].filter((mod) => mod.startsWith("dist/commands/")).sort();
      assert.deepEqual(
        commandModules,
        [],
        `importing the ${route} route eagerly loaded command modules: ${commandModules.join(", ")}`,
      );
    });
  }
});
