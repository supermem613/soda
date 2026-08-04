import { readFileSync, readdirSync } from "node:fs";
import { join, posix, relative, sep } from "node:path";
import {
  validateContractManifest,
  type ContractManifest,
} from "../test/contracts/dsl/manifest.js";

function readManifest(path: string): ContractManifest {
  const manifest = JSON.parse(readFileSync(path, "utf8")) as ContractManifest;
  return validateContractManifest(manifest);
}

function discoverFiles(directory: string, suffix: string): string[] {
  let entries;
  try {
    entries = readdirSync(directory, { withFileTypes: true });
  } catch (error) {
    if (
      error instanceof Error &&
      "code" in error &&
      error.code === "ENOENT"
    ) {
      return [];
    }
    throw error;
  }

  const files: string[] = [];
  for (const entry of entries.sort((left, right) =>
    left.name.localeCompare(right.name),
  )) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) {
      files.push(...discoverFiles(path, suffix));
    } else if (entry.isFile() && entry.name.endsWith(suffix)) {
      files.push(path);
    }
  }
  return files;
}

function projectPath(path: string): string {
  return posix.normalize(path.replaceAll("\\", "/")).replace(/^.\//, "");
}

function relativeProjectPath(root: string, path: string): string {
  return projectPath(relative(root, path));
}

function verifyManifest(path: string): void {
  readManifest(path);
}

function verifyAll(requireContractFiles: boolean): void {
  const root = process.cwd();
  const contractsRoot = join(root, "test", "contracts");
  const manifestPaths = discoverFiles(contractsRoot, ".manifest.json");
  const manifests = manifestPaths.map((path) => readManifest(path));

  if (!requireContractFiles) {
    return;
  }

  const contractPaths = discoverFiles(contractsRoot, ".test.ts").map((path) =>
    relativeProjectPath(root, path),
  );
  const contractPathSet = new Set(contractPaths);
  const coverage = new Map<string, number>();

  for (const manifest of manifests) {
    for (const contract of manifest.contracts) {
      const sourceFile = projectPath(contract.source.file);
      coverage.set(sourceFile, (coverage.get(sourceFile) ?? 0) + 1);
    }
  }

  for (const contractPath of contractPaths) {
    const count = coverage.get(contractPath) ?? 0;
    if (count === 0) {
      throw new Error(`missing contract-file coverage: ${contractPath}`);
    }
    if (count !== 1) {
      throw new Error(`duplicate contract-file coverage: ${contractPath}`);
    }
  }

  for (const sourceFile of coverage.keys()) {
    if (!contractPathSet.has(sourceFile)) {
      throw new Error(`unknown contract-file coverage: ${sourceFile}`);
    }
  }
}

function run(args: string[]): number {
  try {
    if (
      args.length === 2 &&
      args[0] === "--manifest" &&
      args[1].length > 0
    ) {
      verifyManifest(args[1]);
      return 0;
    }

    if (
      args.length === 2 &&
      args[0] === "--all" &&
      args[1] === "--require-contract-files"
    ) {
      verifyAll(true);
      return 0;
    }

    throw new Error(
      "usage: verify-contract-obligations --manifest <path> | --all --require-contract-files",
    );
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    return 1;
  }
}

process.exitCode = run(process.argv.slice(2));
