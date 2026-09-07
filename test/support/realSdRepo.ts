import { execFileSync } from "node:child_process";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { isRuntimeNumber } from "../../src/domain/runtime-type.js";

import { runCli } from "../../src/cli/runCli.js";
import { ExitSignal, type PlatformHost } from "../../src/platform/host.js";
import type { GitBackend } from "../../src/platform/proc.js";
import { initializeOrAdopt } from "../../src/workspace/initialize.js";
import {
  materializeAutocrlfPhantomSeed,
  materializeCaseCollisionSeed,
  materializeFilelogLineHistorySeed,
  materializeFilelogLineHistoryFastImportSeed,
  materializeFilelogPickaxeSeed,
  materializeFilelogPickaxeFastImportSeed,
  materializeFinishBlobSeed,
  materializeFtxtAutocrlfSeed,
  materializeGitattributesDriversSeed,
  materializePlainSeed,
  type FinishBlobSeedMeta,
} from "../contracts/git/plain-seed.js";
import { buildFixture, rootNameForGitConfig } from "./fixtureBuilders.js";
import { removeTempDir } from "./temp.js";
import { recordDirectGitSpawn, recordWorktreeMutation } from "./testBackend.js";
import { palMode } from "./testRepo.js";

export interface RealSdResult {
  status: number;
  stdout: string;
  stderr: string;
}

export interface RealSdRepoOptions {
  gitConfig?: Record<string, string>;
  /**
   * `empty` (default): canonical real-root builder (one cached `git init`).
   * `plain`: zero-git copy of `test/fixtures/interlock-plain-seed` (README.md +
   * hello.txt on main). Use when the test only needs a committed worktree and
   * does not need a custom root gitConfig.
   * `autocrlf-phantom`: zero-git tip with core.autocrlf=true and conf.txt CRLF
   * (`a\\r\\nb\\r\\n`) for phantom-dirty contracts. Rejects gitConfig.
   * `ftxt-autocrlf`: zero-git tip with f.txt under autocrlf (LF blob, CRLF worktree).
   * `finish-blob`: autocrlf-phantom main + dangling sidequest tip objects for finish.
   * `gitattributes-drivers`: plain tip + attribute-matched committed paths.
   * `filelog-pickaxe`: plain tip plus committed pickaxe baseline files.
   * `filelog-line-history`: plain tip plus committed line-history baseline files.
   * `filelog-pickaxe-*-fast-import`: one-shot complete pickaxe history.
   * `filelog-line-history-*-fast-import`: one-shot complete line-history history.
   */
  seed?:
    | "empty"
    | "plain"
    | "autocrlf-phantom"
    | "case-collision"
    | "ftxt-autocrlf"
    | "finish-blob"
    | "gitattributes-drivers"
    | "filelog-pickaxe"
    | "filelog-line-history"
    | "filelog-pickaxe-count-fast-import"
    | "filelog-pickaxe-rename-fast-import"
    | "filelog-pickaxe-path-fast-import"
    | "filelog-line-history-range-fast-import"
    | "filelog-line-history-merge-fast-import";
}

/**
 * Real-git component harness. Unlike TestRepo (which runs over the in-memory
 * MemoryPal and pins autocrlf off), this owns a genuine on-disk git repo and
 * drives the sd CLI in-process against it, so tests can observe git's real
 * EOL/clean-smudge filters. Only usable under the production PAL, which is why
 * callers live under test/contracts/ where run.mjs routes to the real backend.
 */
export class RealSdRepo {
  readonly cwd: string;
  readonly home: string;
  /** Populated when seed is `finish-blob` (dangling tip OIDs for stream fold). */
  readonly finishBlobMeta: FinishBlobSeedMeta | null = null;
  private readonly env: NodeJS.ProcessEnv;
  private adopted = false;

  constructor(opts: RealSdRepoOptions = {}) {
    if (palMode() !== "production") {
      throw new Error("RealSdRepo requires the production PAL (place the test under test/contracts/)");
    }
    this.cwd = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-real-cwd-")));
    this.home = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-real-home-")));
    nodeFs.writeFileSync(path.join(this.home, ".gitconfig-empty"), "");
    this.env = {
      ...process.env,
      HOME: this.home,
      USERPROFILE: this.home,
      LOCALAPPDATA: path.join(this.home, "AppData", "Local"),
      // Ignore the developer's global/system git config so per-user hooks,
      // signing keys, or autocrlf defaults never leak into a fixture repo.
      GIT_CONFIG_GLOBAL: path.join(this.home, ".gitconfig-empty"),
      GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
      // A fixture that seeds an upstream runs git directly inside the bare
      // remote, which git refuses by default (`safe.bareRepository` defaults to
      // `explicit`). Git honours this key ONLY from the GIT_CONFIG_* override
      // slots: writing `[safe] bareRepository = all` into the file named by
      // GIT_CONFIG_GLOBAL is silently ignored, which was verified directly.
      // These slots are safe to hold here because trustedGitEnvFor reassigns
      // slot 0 for soda's own trusted calls, and soda never runs *inside* the
      // bare remote, only fetches from it.
      GIT_CONFIG_COUNT: "1",
      GIT_CONFIG_KEY_0: "safe.bareRepository",
      GIT_CONFIG_VALUE_0: "all",
    };
    const seed = opts.seed ?? "empty";
    if (
      seed === "plain" ||
      seed === "autocrlf-phantom" ||
      seed === "case-collision" ||
      seed === "ftxt-autocrlf" ||
      seed === "finish-blob" ||
      seed === "gitattributes-drivers" ||
      seed === "filelog-pickaxe" ||
      seed === "filelog-line-history" ||
      seed === "filelog-pickaxe-count-fast-import" ||
      seed === "filelog-pickaxe-rename-fast-import" ||
      seed === "filelog-pickaxe-path-fast-import" ||
      seed === "filelog-line-history-range-fast-import" ||
      seed === "filelog-line-history-merge-fast-import"
    ) {
      if (opts.gitConfig && Object.keys(opts.gitConfig).length > 0) {
        throw new Error(`RealSdRepo seed:"${seed}" does not accept gitConfig; use seed:"empty"`);
      }
      // Checked-in seeds already carry identity + gc/maintenance pins.
      // Zero git spawns: no init/add/commit tax for the common committed root.
      if (seed === "plain") {
        materializePlainSeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:plain-seed");
      } else if (seed === "autocrlf-phantom") {
        materializeAutocrlfPhantomSeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:autocrlf-phantom-seed");
      } else if (seed === "case-collision") {
        materializeCaseCollisionSeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:case-collision-seed");
      } else if (seed === "ftxt-autocrlf") {
        materializeFtxtAutocrlfSeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:ftxt-autocrlf-seed");
      } else if (seed === "finish-blob") {
        this.finishBlobMeta = materializeFinishBlobSeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:finish-blob-seed");
      } else if (seed === "filelog-pickaxe") {
        materializeFilelogPickaxeSeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:filelog-pickaxe-seed");
      } else if (seed === "filelog-line-history") {
        materializeFilelogLineHistorySeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:filelog-line-history-seed");
      } else if (seed === "filelog-pickaxe-count-fast-import") {
        materializeFilelogPickaxeFastImportSeed(this.cwd, "count", this.env);
        recordWorktreeMutation(this.cwd, "root:filelog-pickaxe-count-fast-import-seed");
      } else if (seed === "filelog-pickaxe-rename-fast-import") {
        materializeFilelogPickaxeFastImportSeed(this.cwd, "rename", this.env);
        recordWorktreeMutation(this.cwd, "root:filelog-pickaxe-rename-fast-import-seed");
      } else if (seed === "filelog-pickaxe-path-fast-import") {
        materializeFilelogPickaxeFastImportSeed(this.cwd, "path", this.env);
        recordWorktreeMutation(this.cwd, "root:filelog-pickaxe-path-fast-import-seed");
      } else if (seed === "filelog-line-history-range-fast-import") {
        materializeFilelogLineHistoryFastImportSeed(this.cwd, "range", this.env);
        recordWorktreeMutation(this.cwd, "root:filelog-line-history-range-fast-import-seed");
      } else if (seed === "filelog-line-history-merge-fast-import") {
        materializeFilelogLineHistoryFastImportSeed(this.cwd, "merge", this.env);
        recordWorktreeMutation(this.cwd, "root:filelog-line-history-merge-fast-import-seed");
      } else {
        materializeGitattributesDriversSeed(this.cwd);
        recordWorktreeMutation(this.cwd, "root:gitattributes-drivers-seed");
      }
      return;
    }
    const rootName = rootNameForGitConfig(opts.gitConfig);
    const backend: GitBackend = {
      run: (args, opts) => {
        const result = this.gitIn(opts.cwd, [...args]);
        return {
          status: result.status,
          stdout: Buffer.from(result.stdout),
          stderr: result.stderr,
        };
      },
      readHead: (repoRoot) => {
        const head = this.gitIn(repoRoot, ["rev-parse", "HEAD"]);
        return {
          sha: head.status === 0 ? head.stdout.trim() : null,
          ref: null,
        };
      },
    };
    buildFixture(rootName, { repoRoot: this.cwd, backend });
  }

  /** Run real git in the fixture repo with the isolated fixture env. */
  git(args: string[], opts: { input?: Buffer } = {}): RealSdResult {
    return this.gitIn(this.cwd, args, opts);
  }

  /** Run real git in an arbitrary directory with the isolated fixture env. Use
   *  for bare remotes and scratch clones that seed an upstream, so no test file
   *  has to spawn git itself and developer git config never leaks in. */
  gitIn(dir: string, args: string[], opts: { input?: Buffer } = {}): RealSdResult {
    const started = performance.now();
    try {
      const stdout = execFileSync("git", args, {
        cwd: dir,
        env: this.env,
        input: opts.input,
        encoding: "utf8",
      });
      recordDirectGitSpawn(performance.now() - started, { argv: args, cwd: dir, status: 0, stdout });
      return { status: 0, stdout, stderr: "" };
    } catch (err) {
      const e = /* SAFETY: asserted as { status?: number; stdout?: Buffer | string; stderr?: Buffer | string }. */ err as { status?: number; stdout?: Buffer | string; stderr?: Buffer | string };
      recordDirectGitSpawn(performance.now() - started, {
        argv: args,
        cwd: dir,
        status: isRuntimeNumber(e.status) ? e.status : 1,
        stdout: e.stdout ? e.stdout.toString() : "",
        stderr: e.stderr ? e.stderr.toString() : String(err),
      });
      return {
        status: isRuntimeNumber(e.status) ? e.status : 1,
        stdout: e.stdout ? e.stdout.toString() : "",
        stderr: e.stderr ? e.stderr.toString() : String(err),
      };
    }
  }

  writeFile(rel: string, content: string): void {
    const full = path.join(this.cwd, rel);
    nodeFs.mkdirSync(path.dirname(full), { recursive: true });
    nodeFs.writeFileSync(full, content);
    recordWorktreeMutation(this.cwd, `write:${rel}:${content.length}`);
  }

  readBytes(rel: string): Buffer {
    return nodeFs.readFileSync(path.join(this.cwd, rel));
  }

  /** Stage and commit a file with the given exact body via real git. */
  commit(rel: string, content: string, message: string): string {
    this.writeFile(rel, content);
    this.git(["add", rel]);
    this.git(["commit", "-qm", message]);
    return this.headSha();
  }

  /**
   * Resolve HEAD by reading the ref files instead of spawning `git rev-parse`.
   *
   * Every fixture repo is freshly created with gc disabled, so its refs stay
   * loose and readable. The spawn fallback keeps the contract correct if a
   * caller ever packs refs or points `.git` at a worktree file.
   */
  headSha(): string {
    return this.headShaIn(this.cwd);
  }

  /** Same as headSha for an arbitrary worktree or bare remote under this fixture. */
  headShaIn(dir: string): string {
    try {
      const dotGit = path.join(dir, ".git");
      let gitDir = path.join(dir, ".git");
      if (nodeFs.existsSync(dotGit) && nodeFs.statSync(dotGit).isFile()) {
        const content = nodeFs.readFileSync(dotGit, "utf8").trim();
        const line = content.split(/\r?\n/).find((l) => l.startsWith("gitdir: "));
        if (!line) {
          return this.gitIn(dir, ["rev-parse", "HEAD"]).stdout.trim();
        }
        const gd = line.slice("gitdir: ".length).trim();
        gitDir = path.isAbsolute(gd) ? gd : path.resolve(dir, gd);
      } else if (!nodeFs.existsSync(path.join(dir, "HEAD")) && !nodeFs.existsSync(dotGit)) {
        // bare remote: HEAD lives at dir/HEAD
        gitDir = dir;
      } else if (nodeFs.existsSync(path.join(dir, "HEAD")) && !nodeFs.existsSync(dotGit)) {
        gitDir = dir;
      }
      const head = nodeFs.readFileSync(path.join(gitDir, "HEAD"), "utf8").trim();
      if (!head.startsWith("ref:")) {
        return head;
      }
      const ref = head.slice(4).trim();
      const loose = path.join(gitDir, ...ref.split("/"));
      if (nodeFs.existsSync(loose)) {
        const sha = nodeFs.readFileSync(loose, "utf8").trim();
        if (/^[0-9a-f]{40,64}$/.test(sha)) {
          return sha;
        }
      }
      // Linked worktree: ref may live in common git dir.
      const commonFile = path.join(gitDir, "commondir");
      if (nodeFs.existsSync(commonFile)) {
        const commonRel = nodeFs.readFileSync(commonFile, "utf8").trim();
        const common = path.isAbsolute(commonRel) ? commonRel : path.resolve(gitDir, commonRel);
        const commonLoose = path.join(common, ...ref.split("/"));
        if (nodeFs.existsSync(commonLoose)) {
          const sha = nodeFs.readFileSync(commonLoose, "utf8").trim();
          if (/^[0-9a-f]{40,64}$/.test(sha)) {
            return sha;
          }
        }
      }
      return this.gitIn(dir, ["rev-parse", "HEAD"]).stdout.trim();
    } catch {
      return this.gitIn(dir, ["rev-parse", "HEAD"]).stdout.trim();
    }
  }

  /** Porcelain status for a single path (empty when git considers it clean). */
  porcelain(rel: string): string {
    return this.git(["status", "--porcelain", "--", rel]).stdout.trim();
  }

  /**
   * Adopt under the fixture env and mark adopted so later runSd skips a second
   * initializeOrAdopt. Fixtures that plant workspace state before the first
   * PRODUCT call must use this instead of bare initializeOrAdopt(this.cwd).
   */
  async adopt(): Promise<void> {
    if (this.adopted) {
      return;
    }
    const saved = new Map<string, string | undefined>();
    for (const [k, v] of Object.entries(this.env)) {
      saved.set(k, process.env[k]);
      if (v === undefined) {
        delete process.env[k];
      } else {
        process.env[k] = v;
      }
    }
    try {
      await initializeOrAdopt(this.cwd);
      this.adopted = true;
    } finally {
      for (const [k, v] of saved) {
        if (v === undefined) {
          delete process.env[k];
        } else {
          process.env[k] = v;
        }
      }
    }
  }

  /** Run the sd CLI in-process against the fixture repo. */
  async runSd(args: string[]): Promise<RealSdResult> {
    return this.runSdIn(this.cwd, args);
  }

  /** Run the sd CLI in-process with a chosen working directory (for example a
   *  linked sidequest worktree), still under the isolated fixture env. */
  async runSdIn(workingDir: string, args: string[]): Promise<RealSdResult> {
    const out: string[] = [];
    const err: string[] = [];
    let code = 0;
    const host: PlatformHost = {
      out: (s) => out.push(s),
      err: (s) => err.push(s),
      setExitCode: (c) => {
        code = c;
      },
      exit: (c) => {
        throw new ExitSignal(c);
      },
      homeDir: () => this.home,
      exitCode: () => code,
    };
    // Pin fixture env BEFORE adopt and CLI work. initializeOrAdopt reads local
    // git config and installs hooks; without the pin it can cache host
    // system/global keys (core.autocrlf) into the process-lifetime config
    // snapshot and inflate later PRODUCT spawns (filterAffectedPaths).
    const saved = new Map<string, string | undefined>();
    for (const [k, v] of Object.entries(this.env)) {
      saved.set(k, process.env[k]);
      if (v === undefined) {
        delete process.env[k];
      } else {
        process.env[k] = v;
      }
    }
    let status: number;
    try {
      if (!this.adopted) {
        await initializeOrAdopt(this.cwd);
        this.adopted = true;
      }
      status = await runCli(args, host, { workingDir });
    } catch (e) {
      if (e instanceof ExitSignal) {
        status = code;
      } else {
        throw e;
      }
    } finally {
      for (const [k, v] of saved) {
        if (v === undefined) {
          delete process.env[k];
        } else {
          process.env[k] = v;
        }
      }
    }
    return { status, stdout: out.join(""), stderr: err.join("") };
  }

  /** Reads pending.json directly for inspection and bypasses locks, mirroring the TestRepo helper. */
  readPending(): { changelists: Record<string, { files: Array<{ depotPath: string; action: string; haveRev: string }> }> } {
    const dir = path.join(this.cwd, ".sd", "worktrees");
    const entries = nodeFs.readdirSync(dir);
    if (entries.length !== 1) {
      throw new Error(`expected exactly one workspace worktree dir, found ${entries.length}`);
    }
    return JSON.parse(nodeFs.readFileSync(path.join(dir, entries[0], "pending.json"), "utf8"));
  }

  destroy(): void {
    // removeTempDir clears read-only git objects and retries EPERM/EBUSY under
    // suite load; bare rmSync maxRetries alone still flakes on Windows.
    removeTempDir(this.cwd);
    removeTempDir(this.home);
  }
}
