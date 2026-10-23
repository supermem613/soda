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
  openedFiles: OpenedFileRecord[];
  chunkOwnership: Record<string, unknown[]>;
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
    fs.cpSync(path.join(root, "src"), path.join(packageRoot, "src"), { recursive: true });
    fs.mkdirSync(path.join(packageRoot, "scripts"), { recursive: true });
    fs.copyFileSync(path.join(root, "scripts", "bundle.mjs"), path.join(packageRoot, "scripts", "bundle.mjs"));
    fs.copyFileSync(path.join(root, "package.json"), path.join(packageRoot, "package.json"));

    run("npm", [
      "install",
      "--prefix",
      installRoot,
      "--no-audit",
      "--no-fund",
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
    fs.writeFileSync(path.join(repoRoot, "f.txt"), "1\n2\n3\n", "utf8");
    run("git", ["add", "f.txt"], repoRoot);
    run("git", ["commit", "-qm", "seed"], repoRoot);

    run(process.execPath, [cli, "init"], repoRoot);
    fs.writeFileSync(path.join(repoRoot, "f.txt"), "1\nB\n3\n", "utf8");
    run(process.execPath, [cli, "chunk", "-c", "cl-owner", "f.txt:2-2"], repoRoot);
    run(process.execPath, [cli, "assign", "-c", "cl-owner", "f.txt"], repoRoot);

    // SAFETY: asserted as the public opened envelope; the harness reads only changelist file records.
    const opened = JSON.parse(run(process.execPath, [cli, "opened", "-c", "cl-owner"], repoRoot)) as {
      data: { changelists: Array<{ files: OpenedFileRecord[] }> };
    };
    // SAFETY: asserted as the persisted pending ownership field; the harness reads only chunkOwnership.
    const pending = JSON.parse(
      fs.readFileSync(path.join(repoRoot, ".sd", "worktrees", "main", "pending.json"), "utf8"),
    ) as {
      chunkOwnership?: Record<string, unknown[]>;
    };

    return {
      openedFiles: opened.data.changelists.flatMap((changelist) => changelist.files),
      chunkOwnership: pending.chunkOwnership ?? {},
    };
  } finally {
    fs.rmSync(fixtureRoot, { recursive: true, force: true });
  }
}
