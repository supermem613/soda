import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import ts from "typescript";

const skip = new Set([".git", ".sd", ".soda", "node_modules", "test-results", "coverage", "dist"]);
const MAX_PREPARED_FILES = 10_000;

export function prepareCompiledTests(root = process.cwd(), { log = console.log } = {}) {
  const outDir = path.join(root, "test-results", "compiled");
  const skipped = new Set();
  let preparedFiles = 0;

  function repoRelative(file) {
    return path.relative(root, file).split(path.sep).join("/");
  }

  function skipEntry(file) {
    skipped.add(repoRelative(file));
  }

  function countPreparedFile(file) {
    preparedFiles += 1;
    if (preparedFiles > MAX_PREPARED_FILES) {
      throw new Error(`compiled test preparation exceeded ${MAX_PREPARED_FILES} files at ${repoRelative(file)}; add generated state to the skip list instead of copying it`);
    }
  }

  function prepareTree(src, dest) {
    mkdirSync(dest, { recursive: true });
    for (const entry of readdirSync(src, { withFileTypes: true })) {
      if (skip.has(entry.name)) {
        skipEntry(path.join(src, entry.name));
        continue;
      }
      const srcPath = path.join(src, entry.name);
      const destPath = path.join(dest, entry.name);
      if (entry.isDirectory()) {
        prepareTree(srcPath, destPath);
        continue;
      }
      if (entry.isSymbolicLink()) {
        copyFileSync(srcPath, destPath);
        countPreparedFile(destPath);
        continue;
      }
      if (entry.name.endsWith(".d.ts")) {
        continue;
      }
      if (entry.name.endsWith(".ts")) {
        const source = readFileSync(srcPath, "utf8");
        writeFileSync(destPath, source, "utf8");
        countPreparedFile(destPath);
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
        const jsPath = `${destPath.slice(0, -3)}.js`;
        writeFileSync(jsPath, output.outputText, "utf8");
        countPreparedFile(jsPath);
        if (output.sourceMapText) {
          writeFileSync(`${jsPath}.map`, output.sourceMapText, "utf8");
          countPreparedFile(`${jsPath}.map`);
        }
      } else {
        copyFileSync(srcPath, destPath);
        countPreparedFile(destPath);
      }
    }
  }

  rmSync(outDir, { recursive: true, force: true });
  prepareTree(root, outDir);

  if (!existsSync(path.join(outDir, "test", "run.mjs"))) {
    throw new Error("compiled test tree is missing test/run.mjs");
  }

  const result = { ok: true, outDir: repoRelative(outDir), preparedFiles, skipped: [...skipped].sort() };
  log(JSON.stringify(result));
  return result;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  prepareCompiledTests();
}
