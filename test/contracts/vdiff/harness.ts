import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { realRunCheck, requireGitBackend, type CommandResult } from "../../../src/platform/proc.js";
import { removeTempDir } from "../../support/temp.js";

function repoRoot(): string {
  const cwd = process.cwd();
  return cwd.endsWith(path.join("test-results", "compiled"))
    ? path.resolve(cwd, "..", "..")
    : cwd;
}

const DIST_CLI = path.join(repoRoot(), "dist", "cli.js");

export class VdiffContractRepo {
  readonly cwd: string;
  readonly home: string;

  constructor() {
    this.cwd = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-contract-cwd-")));
    this.home = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-contract-home-")));
    const init = requireGitBackend().init?.(this.cwd, { cwd: this.cwd })
      ?? { status: requireGitBackend().run(["init"], { cwd: this.cwd }).status, stdout: "", stderr: "" };
    if (init.status !== 0) {
      throw new Error(`git init failed: ${init.stderr || init.stdout}`);
    }
    this.runGit(["config", "--local", "user.email", "contract@example.invalid"]);
    this.runGit(["config", "--local", "user.name", "Contract"]);
  }

  writeFile(relativePath: string, content: string): void {
    const target = path.join(this.cwd, relativePath);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, content, "utf8");
  }

  commit(relativePath: string, content: string, message: string): void {
    this.writeFile(relativePath, content);
    this.runGit(["add", relativePath]);
    this.runGit(["commit", "-qm", message]);
  }

  runSd(args: string[], timeoutMs = 10_000): CommandResult {
    return realRunCheck(process.execPath, [DIST_CLI, ...args], this.cwd, timeoutMs, this.childEnv());
  }

  destroy(): void {
    removeTempDir(this.cwd);
    removeTempDir(this.home);
  }

  private runGit(args: string[]): void {
    const result = requireGitBackend().run(args, { cwd: this.cwd });
    if (result.status !== 0) {
      throw new Error(`git ${args.join(" ")} failed: ${result.stderr || result.stdout.toString("utf8")}`);
    }
  }

  private childEnv(): NodeJS.ProcessEnv {
    const env = { ...process.env };
    delete env.NODE_OPTIONS;
    env.HOME = this.home;
    env.USERPROFILE = this.home;
    env.LOCALAPPDATA = path.join(this.home, "AppData", "Local");
    env.GIT_CONFIG_GLOBAL = path.join(this.home, ".gitconfig-empty");
    env.GIT_CONFIG_SYSTEM = process.platform === "win32" ? "NUL" : "/dev/null";
    return env;
  }
}
