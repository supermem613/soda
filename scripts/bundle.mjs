import { build } from "esbuild";
import { rmSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const outdir = join(root, "dist", "bundle");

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
  logLevel: "info",
});
