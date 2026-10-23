import { build } from "esbuild";
import { readFileSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join, resolve } from "node:path";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const packageVersion = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).version;

// The output directory is wiped before every build, so two builds sharing one
// directory will delete a bundle another process is executing. Callers that can
// run concurrently, such as the child-CLI test harness, must pass their own.
const args = process.argv.slice(2);
const outdirIndex = args.indexOf("--outdir");
const outdir = outdirIndex >= 0 && args[outdirIndex + 1]
  ? resolve(args[outdirIndex + 1])
  : join(root, "dist", "bundle");

rmSync(outdir, { recursive: true, force: true });

// proper-lockfile is CommonJS and calls require() for node builtins such as
// "path". esbuild's ESM output routes those calls through a shim that throws
// unless a real require exists in scope. Supply one per emitted chunk with
// createRequire so the bundled CommonJS dependencies keep working.
const banner = {
  js: 'import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);',
};

// Code splitting keeps the lazy command boundaries. Every await import() in the
// CLI becomes a separate chunk, so a hot command like status still loads only
// the eager core plus its own chunk, not every command module.
await build({
  entryPoints: [join(root, "src", "cli.ts")],
  bundle: true,
  splitting: true,
  format: "esm",
  platform: "node",
  target: "node22",
  outdir,
  banner,
  define: {
    "globalThis.__SODA_BUILD_VERSION__": JSON.stringify(packageVersion),
  },
  // terminal-kit discovers terminal definitions from package files at runtime.
  // Keep it external so esbuild does not parse those non-JavaScript assets.
  external: ["terminal-kit", "@supermem613/grits"],
  logLevel: "info",
});
