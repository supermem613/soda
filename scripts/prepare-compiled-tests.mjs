import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import ts from "typescript";
import { withCompiledOutputLock } from "./compiled-output-lock.mjs";

const skip = new Set([".git", ".sd", ".soda", "node_modules", "test-results", "coverage"]);
const skipPaths = new Set(["rust/target"]);
const MAX_PREPARED_FILES = 10_000;

export async function prepareCompiledTests(root = process.cwd(), { log } = {}) {
  return await withCompiledOutputLock(root, async () => {
    const outDir = path.join(root, "test-results", "compiled");
    const skipped = new Set();
    const expected = new Set();
    let preparedFiles = 0;

    function repoRelative(file) {
      return path.relative(root, file).split(path.sep).join("/");
    }

    function skipEntry(file) {
      skipped.add(repoRelative(file));
    }

    function countPreparedFile(file) {
      expected.add(file);
      preparedFiles += 1;
      if (preparedFiles > MAX_PREPARED_FILES) {
        throw new Error(`compiled test preparation exceeded ${MAX_PREPARED_FILES} files at ${repoRelative(file)}; add generated state to the skip list instead of copying it`);
      }
    }

    function sameContent(destPath, srcBytes) {
      try {
        return readFileSync(destPath).equals(srcBytes);
      } catch {
        return false;
      }
    }

    function prepareTree(src, dest) {
      mkdirSync(dest, { recursive: true });
      for (const entry of readdirSync(src, { withFileTypes: true })) {
        const srcPath = path.join(src, entry.name);
        if (skip.has(entry.name) || skipPaths.has(repoRelative(srcPath))) {
          skipEntry(srcPath);
          continue;
        }
        const destPath = path.join(dest, entry.name);
        if (entry.isDirectory()) {
          prepareTree(srcPath, destPath);
          continue;
        }
        if (entry.isSymbolicLink()) {
          const srcBytes = readFileSync(srcPath);
          if (!sameContent(destPath, srcBytes)) {
            copyFileSync(srcPath, destPath);
          }
          countPreparedFile(destPath);
          continue;
        }
        if (entry.name.endsWith(".d.ts")) {
          continue;
        }
        if (entry.name.endsWith(".ts")) {
          const jsPath = `${destPath.slice(0, -3)}.js`;
          const mapPath = `${jsPath}.map`;
          countPreparedFile(destPath);
          countPreparedFile(jsPath);
          countPreparedFile(mapPath);
          const source = readFileSync(srcPath, "utf8");
          if (sameContent(destPath, Buffer.from(source, "utf8")) && existsSync(jsPath)) {
            continue;
          }
          writeFileSync(destPath, source, "utf8");
          let output;
          try {
            output = ts.transpileModule(source, {
              compilerOptions: {
                target: ts.ScriptTarget.ES2022,
                module: ts.ModuleKind.ES2022,
                moduleResolution: ts.ModuleResolutionKind.Bundler,
                esModuleInterop: true,
                sourceMap: true,
              },
              fileName: srcPath,
            });
          } catch (err) {
            throw new Error(`failed to transpile ${path.relative(root, srcPath)}: ${err instanceof Error ? err.message : String(err)}`);
          }
          writeFileSync(jsPath, output.outputText, "utf8");
          if (output.sourceMapText) {
            writeFileSync(mapPath, output.sourceMapText, "utf8");
          } else {
            expected.delete(mapPath);
          }
        } else {
          const srcBytes = readFileSync(srcPath);
          if (!sameContent(destPath, srcBytes)) {
            copyFileSync(srcPath, destPath);
          }
          countPreparedFile(destPath);
        }
      }
    }

    function pruneStale(dir) {
      if (!existsSync(dir)) {
        return;
      }
      for (const entry of readdirSync(dir, { withFileTypes: true })) {
        const entryPath = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          pruneStale(entryPath);
          if (readdirSync(entryPath).length === 0) {
            rmSync(entryPath, { recursive: true, force: true });
          }
          continue;
        }
        if (!expected.has(entryPath)) {
          rmSync(entryPath, { force: true });
        }
      }
    }

    prepareTree(root, outDir);
    pruneStale(outDir);

    if (!existsSync(path.join(outDir, "test", "run.mjs"))) {
      throw new Error("compiled test tree is missing test/run.mjs");
    }

    // Warm the seeded child-CLI template when this tree has the component
    // harness. Unit fixtures for prepare-compiled-tests itself do not ship
    // childCli.js, so skip warming there instead of failing the import.
    const childCliPath = path.join(outDir, "test", "component", "childCli.js");
    /** @type {Record<string, string>} */
    const warmed = {};
    if (existsSync(childCliPath)) {
      const { ensureSeededChildCliTemplates } = await import(
        pathToFileURL(childCliPath).href,
      );
      warmed.seededChildCliWorktree = repoRelative(ensureSeededChildCliTemplates(root).worktree);
    }
    // Warm the vscode extension incremental graph so suite typecheck is near a
    // no-op when sources are unchanged (exclusive wall under load).
    const extTsconfig = path.join(root, "extensions", "vscode", "tsconfig.json");
    const tscJs = path.join(root, "node_modules", "typescript", "bin", "tsc");
    if (existsSync(extTsconfig) && existsSync(tscJs)) {
      const tsBuildInfo = path.join(root, "test-results", "vscode-extension.tsbuildinfo");
      mkdirSync(path.dirname(tsBuildInfo), { recursive: true });
      const { spawnSync } = await import("node:child_process");
      const syncCheck = spawnSync(
        process.execPath,
        [path.join(root, "scripts", "sync-vscode-core.mjs"), "--check"],
        { cwd: root, encoding: "utf8" },
      );
      if (syncCheck.status !== 0) {
        throw new Error(
          `prepare-tests vscode generated-core check failed:\n${syncCheck.stdout || ""}\n${syncCheck.stderr || ""}`,
        );
      }
      const warm = spawnSync(
        process.execPath,
        [tscJs, "-p", path.join(root, "extensions", "vscode"), "--incremental", "--tsBuildInfoFile", tsBuildInfo, "--pretty", "false"],
        { cwd: path.join(root, "extensions", "vscode"), encoding: "utf8" },
      );
      if (warm.status !== 0) {
        throw new Error(
          `prepare-tests vscode typecheck warm failed:\n${warm.stdout || ""}\n${warm.stderr || ""}`,
        );
      }
      warmed.vscodeTsBuildInfo = repoRelative(tsBuildInfo);
    }
    const result = {
      ok: true,
      outDir: repoRelative(outDir),
      preparedFiles,
      skipped: [...skipped].sort(),
      ...warmed,
    };
    log?.(JSON.stringify(result));
    return result;
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    await prepareCompiledTests();
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
