import { fs } from "./hostFs.js";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

interface SodaBuildGlobal {
  __SODA_BUILD_VERSION__?: string;
}

// Resolve the soda install root by walking up from a starting directory to the
// nearest ancestor whose package.json declares name "soda". A fixed number of
// ".." segments cannot serve every build layout. The tsc dist output places
// modules at dist/, dist/cli/, and dist/commands/, while the flat esbuild
// bundle places every chunk in one directory, so their depths to the package
// root differ. Walking up to the marked package.json resolves the root under
// either layout and for a global npm install under node_modules/soda.
export function findSodaRoot(startDir: string): string {
  let dir = startDir;
  for (;;) {
    const pkgPath = join(dir, "package.json");
    if (fs.existsSync(pkgPath)) {
      try {
        const parsed = /* SAFETY: asserted as { name?: string }. */ JSON.parse(fs.readFileSync(pkgPath, "utf8")) as { name?: string };
        if (parsed.name === "soda") {
          return dir;
        }
      } catch {
        // A malformed or unreadable package.json here is not the soda root.
        // Keep walking up rather than failing on an unrelated manifest.
      }
    }
    const parent = dirname(dir);
    if (parent === dir) {
      throw new Error(`Unable to locate the soda install root from ${startDir}`);
    }
    dir = parent;
  }
}

export function moduleDir(moduleUrl: string): string {
  return dirname(fileURLToPath(moduleUrl));
}

export function readSodaVersion(startDir: string): string {
  const root = findSodaRoot(startDir);
  const pkg = /* SAFETY: asserted as { version: string }. */ JSON.parse(fs.readFileSync(join(root, "package.json"), "utf8")) as { version: string };
  const buildVersion = /* SAFETY: the bundle defines only this optional string property on globalThis. */ (globalThis as SodaBuildGlobal).__SODA_BUILD_VERSION__;
  if (buildVersion !== undefined && buildVersion !== pkg.version) {
    throw new Error(
      `stale Soda bundle: executable was built for ${buildVersion}, but package metadata reports ${pkg.version}. Run 'npm run build:bundle' in ${root} or reinstall Soda.`,
    );
  }
  return buildVersion ?? pkg.version;
}
