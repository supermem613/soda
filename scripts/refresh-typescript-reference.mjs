import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const target = path.join(
  root,
  "rust",
  "tests",
  "fixtures",
  "typescript_reference_manifest.json",
);
const refreshInstruction = "Run npm run refresh:typescript-reference.";

function relativePath(file) {
  return path.relative(root, file).split(path.sep).join("/");
}

function listFiles(directory, include) {
  const files = [];

  function visit(current) {
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const file = path.join(current, entry.name);
      if (entry.isDirectory()) {
        visit(file);
      } else if (entry.isFile() && include(entry.name)) {
        files.push(file);
      }
    }
  }

  visit(directory);
  return files;
}

function fileRecord(file) {
  const bytes = fs.readFileSync(file);
  return {
    path: relativePath(file),
    sha256: createHash("sha256").update(bytes).digest("hex"),
    bytes: bytes.length,
  };
}

function recordsUnder(directory, include) {
  return listFiles(directory, include)
    .map(fileRecord)
    .sort((left, right) => {
      if (left.path < right.path) {
        return -1;
      }
      if (left.path > right.path) {
        return 1;
      }
      return 0;
    });
}

function buildManifest() {
  const packageJson = JSON.parse(
    fs.readFileSync(path.join(root, "package.json"), "utf8"),
  );
  const bundleFiles = recordsUnder(
    path.join(root, "dist", "bundle"),
    () => true,
  );
  const testSources = [
    ...recordsUnder(
      path.join(root, "test", "component"),
      (name) => name.endsWith(".test.ts"),
    ),
    ...recordsUnder(
      path.join(root, "test", "contracts"),
      (name) => name.endsWith(".test.ts"),
    ),
  ].sort((left, right) => {
    if (left.path < right.path) {
      return -1;
    }
    if (left.path > right.path) {
      return 1;
    }
    return 0;
  });

  if (bundleFiles.length === 0) {
    throw new Error("dist/bundle contains no regular files");
  }
  if (testSources.length === 0) {
    throw new Error("test/component and test/contracts contain no test sources");
  }

  return {
    schemaVersion: 1,
    cliVersion: packageJson.version,
    bundleFiles,
    testSources,
  };
}

function canonicalJson(value) {
  return `${JSON.stringify(value, null, 2)}\n`;
}

try {
  const expected = canonicalJson(buildManifest());
  if (process.argv.includes("--check")) {
    if (!fs.existsSync(target)) {
      throw new Error(`${relativePath(target)} is missing`);
    }
    if (fs.readFileSync(target, "utf8") !== expected) {
      throw new Error(`${relativePath(target)} is stale`);
    }
  } else {
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, expected, "utf8");
  }
} catch (error) {
  const message = error instanceof Error ? error.message : String(error);
  console.error(`${message}. ${refreshInstruction}`);
  process.exitCode = 1;
}
