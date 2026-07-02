import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";

const root = process.cwd();
const outDir = path.join(root, "test-results", "compiled");
const skip = new Set([".git", "node_modules", "test-results", "coverage"]);

function prepareTree(src, dest) {
  mkdirSync(dest, { recursive: true });
  for (const entry of readdirSync(src, { withFileTypes: true })) {
    if (skip.has(entry.name)) {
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
      continue;
    }
    if (entry.name.endsWith(".d.ts")) {
      continue;
    }
    if (entry.name.endsWith(".ts")) {
      const source = readFileSync(srcPath, "utf8");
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
      const jsPath = `${destPath.slice(0, -3)}.js`;
      writeFileSync(jsPath, output.outputText, "utf8");
      if (output.sourceMapText) {
        writeFileSync(`${jsPath}.map`, output.sourceMapText, "utf8");
      }
    } else {
      copyFileSync(srcPath, destPath);
    }
  }
}

rmSync(outDir, { recursive: true, force: true });
prepareTree(root, outDir);

if (!existsSync(path.join(outDir, "test", "run.mjs"))) {
  throw new Error("compiled test tree is missing test/run.mjs");
}

console.log(JSON.stringify({ ok: true, outDir: path.relative(root, outDir).split(path.sep).join("/") }));
