import fs from "node:fs";
import path from "node:path";
import { runCheck } from "../../src/platform/proc.js";

interface OpenedFileRecord {
  path: string;
  rev: string;
  action: string;
  type: string;
}

export interface LocalInstallConversionResult {
  preAssignOwnerCount: number;
  preAssignChunkCount: number;
  openedFiles: OpenedFileRecord[];
  chunkOwners: string[];
  pendingVersion: number;
}

export interface StaleBundleVersionResult {
  builtVersion: string;
  runtimeVersion: string;
  status: number;
  stdout: string;
  stderr: string;
}

interface LocalPackageManifest {
  name: string;
  version: string;
  type?: string;
  bin?: Record<string, string>;
  dependencies?: Record<string, string>;
  engines?: Record<string, string>;
  scripts?: Record<string, string>;
}

function run(tool: string, args: string[], cwd: string): string {
  const result = runCheck(tool, args, cwd);
  if (result.status !== 0) {
    throw new Error(result.stderr || result.stdout);
  }
  return result.stdout;
}

export function installAndConvertLocalPackage(root: string): LocalInstallConversionResult {
  const fixtureParent = path.join(root, "test-results");
  fs.mkdirSync(fixtureParent, { recursive: true });
  const fixtureRoot = fs.mkdtempSync(path.join(fixtureParent, "soda-local-install-"));
  const packageRoot = path.join(fixtureRoot, "package");
  const installRoot = path.join(fixtureRoot, "install");
  const repoRoot = path.join(fixtureRoot, "repo");
  try {
    fs.mkdirSync(packageRoot, { recursive: true });
    fs.mkdirSync(path.join(packageRoot, "dist"), { recursive: true });
    fs.cpSync(path.join(root, "dist", "bundle"), path.join(packageRoot, "dist", "bundle"), { recursive: true });
    const sourcePackage = /* SAFETY: package.json supplies the package identity and install fields used by this fixture. */
      JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8")) as LocalPackageManifest;
    // This fixture installs the already-built bundle. Source lifecycle scripts would make the
    // temporary package rebuild itself from files that the fixture intentionally does not copy.
    delete sourcePackage.scripts;
    fs.writeFileSync(path.join(packageRoot, "package.json"), `${JSON.stringify(sourcePackage, null, 2)}\n`, "utf8");

    run("npm", [
      "install",
      "--prefix",
      installRoot,
      "--no-audit",
      "--no-fund",
      "--ignore-scripts",
      packageRoot,
    ], root);

    const cli = path.join(installRoot, "node_modules", "soda", "dist", "bundle", "cli.js");
    if (!fs.existsSync(cli)) {
      throw new Error("local-folder install did not contain a freshly built CLI bundle");
    }

    fs.mkdirSync(repoRoot, { recursive: true });
    run("git", ["init", "-q"], repoRoot);
    run("git", ["config", "user.email", "fixture@soda.test"], repoRoot);
    run("git", ["config", "user.name", "soda fixture"], repoRoot);
    run("git", ["config", "core.autocrlf", "false"], repoRoot);
    fs.writeFileSync(path.join(repoRoot, "f.txt"), "1\n2\n3\n4\n5\n", "utf8");
    run("git", ["add", "f.txt"], repoRoot);
    run("git", ["commit", "-qm", "seed"], repoRoot);

    run(process.execPath, [cli, "init"], repoRoot);
    fs.writeFileSync(path.join(repoRoot, "f.txt"), "1\nB\n3\nD\n5\n", "utf8");
    run(process.execPath, [cli, "chunk", "-c", "cl-owner", "f.txt:2-2"], repoRoot);
    // SAFETY: asserted as the persisted pending file and ownership fields used by the package contract.
    const beforeAssign = JSON.parse(
      fs.readFileSync(path.join(repoRoot, ".sd", "worktrees", "main", "pending.json"), "utf8"),
    ) as {
      changelists: Record<string, { files: Array<{ depotPath: string }> }>;
      ownership?: Record<string, { regions: Array<{ kind: string; cl?: string }> }>;
    };
    const depotPath = "//depot/f.txt";
    run(process.execPath, [cli, "assign", "-c", "cl-owner", "f.txt"], repoRoot);

    // SAFETY: asserted as the public opened envelope; the harness reads only changelist file records.
    const opened = JSON.parse(run(process.execPath, [cli, "opened", "-c", "cl-owner"], repoRoot)) as {
      data: { changelists: Array<{ files: OpenedFileRecord[] }> };
    };
    // SAFETY: asserted as the persisted schema version emitted by the installed CLI.
    const pending = JSON.parse(
      fs.readFileSync(path.join(repoRoot, ".sd", "worktrees", "main", "pending.json"), "utf8"),
    ) as {
      version: number;
    };
    // SAFETY: asserted as the public chunk records emitted by the installed CLI.
    const chunks = JSON.parse(run(process.execPath, [cli, "chunks", "f.txt"], repoRoot)) as {
      data: Array<{ cl: string }>;
    };

    return {
      preAssignOwnerCount: Object.values(beforeAssign.changelists)
        .flatMap((changelist) => changelist.files)
        .filter((file) => file.depotPath === depotPath).length,
      preAssignChunkCount: beforeAssign.ownership?.[depotPath]?.regions
        .filter((region) => region.kind === "edit" && region.cl === "cl-owner").length ?? 0,
      openedFiles: opened.data.changelists.flatMap((changelist) => changelist.files),
      chunkOwners: chunks.data.map((chunk) => chunk.cl),
      pendingVersion: pending.version,
    };
  } finally {
    fs.rmSync(fixtureRoot, { recursive: true, force: true });
  }
}

export function runStaleBundleVersionFixture(root: string): StaleBundleVersionResult {
  const fixtureParent = path.join(root, "test-results");
  fs.mkdirSync(fixtureParent, { recursive: true });
  const fixtureRoot = fs.mkdtempSync(path.join(fixtureParent, "soda-stale-bundle-"));
  const bundleRoot = path.join(fixtureRoot, "dist", "bundle");
  try {
    const sourcePackage = /* SAFETY: asserted as the package identity fields read by this fixture. */ JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8")) as {
      name: string;
      version: string;
    };
    fs.writeFileSync(path.join(fixtureRoot, "package.json"), `${JSON.stringify(sourcePackage, null, 2)}\n`, "utf8");
    fs.cpSync(path.join(root, "dist", "bundle"), bundleRoot, { recursive: true });

    const [major, minor, patch] = sourcePackage.version.split(".").map(Number);
    const runtimeVersion = `${major}.${minor}.${patch + 1}`;
    fs.writeFileSync(
      path.join(fixtureRoot, "package.json"),
      `${JSON.stringify({ ...sourcePackage, version: runtimeVersion }, null, 2)}\n`,
      "utf8",
    );

    const result = runCheck(process.execPath, [path.join(bundleRoot, "cli.js"), "schema"], fixtureRoot);
    return {
      builtVersion: sourcePackage.version,
      runtimeVersion,
      status: result.status,
      stdout: result.stdout,
      stderr: result.stderr,
    };
  } finally {
    fs.rmSync(fixtureRoot, { recursive: true, force: true });
  }
}
