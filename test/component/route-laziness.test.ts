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
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { registerHooks } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");
const DIST_ROUTES = path.join(REPO_ROOT, "dist", "cli-routes");
const ROUTES = ["artifacts", "change", "history", "meta", "repo", "sidequest", "worktree"];
const distBuilt = fs.existsSync(path.join(DIST_ROUTES, "worktree.js"));

function normalizeDistModule(url: string): string | undefined {
  if (!url.startsWith("file://")) {
    return undefined;
  }
  const abs = fileURLToPath(url);
  const rel = path.relative(REPO_ROOT, abs).split(path.sep).join("/");
  return rel.startsWith("dist/") ? rel : undefined;
}

/** Import `routeFile` in-process and return the `dist/` module set it loaded. */
async function distModulesLoadedByImporting(routeFile: string): Promise<Set<string>> {
  const loaded = new Set<string>();
  registerHooks({
    resolve(specifier, context, nextResolve) {
      const resolved = nextResolve(specifier, context);
      if (isRuntimeString(resolved.url)) {
        loaded.add(resolved.url);
      }
      return resolved;
    },
    load(url, context, nextLoad) {
      loaded.add(url);
      return nextLoad(url, context);
    },
  });

  const routeUrl = new URL(pathToFileURL(routeFile).href);
  routeUrl.searchParams.set("route-laziness", "1");
  await import(routeUrl.href);

  return new Set([...loaded].map(normalizeDistModule).filter((mod): mod is string => mod !== undefined));
}

describe("cli route modules load their commands lazily", () => {
  for (const route of ROUTES) {
    it(`importing the ${route} route pulls in no command module`, async () => {
      assert.ok(distBuilt, "dist route modules missing; run npm run build");
      const loaded = await distModulesLoadedByImporting(path.join(DIST_ROUTES, `${route}.js`));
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
