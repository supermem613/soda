import { isRuntimeFunction, isRuntimeString } from "../domain/runtime-type.js";
import type { GitBackend, GitStreamResult, ProcResult, ProcRunOpts } from "../platform/proc.js";
import { realGritsSlotRun, requireGitBackend, setGitBackend } from "../platform/proc.js";
import { gitConfigListFromFiles } from "./configList.js";
import { dispatchGitArgs } from "./dispatch.js";
import { gitLsFilesSFromIndex } from "./lsFiles.js";
import type { GritsGit, GritsPalContext } from "./types.js";

export type { GritsGit, GritsGitSlot, GritsPalContext } from "./types.js";

function stdinText(opts: ProcRunOpts): string | undefined {
  if (opts.stdin === undefined) {
    return undefined;
  }
  if (isRuntimeString(opts.stdin)) {
    return opts.stdin;
  }
  return opts.stdin.toString("utf8");
}

function palResult(stdout: string): ProcResult {
  return { status: 0, stdout: Buffer.from(stdout, "utf8"), stderr: "" };
}

/**
 * GitBackend that prefers the published grits `git` PAL.
 * Unmapped argv and PAL failures write stderr immediately and fall back to inner.
 */
export class GritsGitBackend implements GitBackend {
  constructor(
    private readonly inner: GitBackend,
    private readonly git: GritsGit,
    private readonly warn: (line: string) => void,
    private readonly gritsModuleUrl?: string,
  ) {}

  readHead(repoRoot: string): { sha: string | null; ref: string | null } {
    return this.inner.readHead(repoRoot);
  }

  hasRepo?(repoRoot: string): boolean {
    return this.inner.hasRepo?.(repoRoot) === true;
  }

  run(args: string[], opts: ProcRunOpts): ProcResult {
    const mapped = dispatchGitArgs(args, opts.cwd, stdinText(opts));
    if (mapped === null) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}\n`);
      return this.inner.run(args, opts);
    }
    if (mapped.kind === "config-list") {
      return gitConfigListFromFiles(opts.cwd, mapped.localOnly);
    }
    if (mapped.kind === "ls-files-s") {
      return this.serveLsFilesS(args, opts);
    }
    const served = this.runPalSync(mapped.slot, mapped.context, args, opts);
    return served ?? this.inner.run(args, opts);
  }

  async runAsync(args: string[], opts: ProcRunOpts): Promise<ProcResult> {
    const mapped = dispatchGitArgs(args, opts.cwd, stdinText(opts));
    if (mapped === null) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}\n`);
      return this.inner.runAsync ? this.inner.runAsync(args, opts) : this.inner.run(args, opts);
    }
    if (mapped.kind === "config-list") {
      return gitConfigListFromFiles(opts.cwd, mapped.localOnly);
    }
    if (mapped.kind === "ls-files-s") {
      return this.serveLsFilesS(args, opts);
    }
    const served = await this.runPal(mapped.slot, mapped.context, args);
    if (served) {
      return served;
    }
    return this.inner.runAsync ? this.inner.runAsync(args, opts) : this.inner.run(args, opts);
  }

  async runStreamAsync(
    args: string[],
    opts: ProcRunOpts,
    onChunk: (chunk: Buffer) => void,
  ): Promise<GitStreamResult> {
    const mapped = dispatchGitArgs(args, opts.cwd, stdinText(opts));
    if (mapped === null) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}\n`);
      if (this.inner.runStreamAsync) {
        return this.inner.runStreamAsync(args, opts, onChunk);
      }
      const buffered = this.inner.run(args, opts);
      if (buffered.stdout.length > 0) {
        onChunk(buffered.stdout);
      }
      return { status: buffered.status, stderr: buffered.stderr };
    }
    if (mapped.kind === "config-list") {
      const listed = gitConfigListFromFiles(opts.cwd, mapped.localOnly);
      if (listed.stdout.length > 0) {
        onChunk(listed.stdout);
      }
      return { status: listed.status, stderr: listed.stderr };
    }
    if (mapped.kind === "ls-files-s") {
      const listed = this.serveLsFilesS(args, opts);
      if (listed.stdout.length > 0) {
        onChunk(listed.stdout);
      }
      return { status: listed.status, stderr: listed.stderr };
    }
    const served = await this.runPal(mapped.slot, mapped.context, args);
    if (served) {
      if (served.stdout.length > 0) {
        onChunk(served.stdout);
      }
      return { status: served.status, stderr: served.stderr };
    }
    if (this.inner.runStreamAsync) {
      return this.inner.runStreamAsync(args, opts, onChunk);
    }
    const buffered = this.inner.run(args, opts);
    if (buffered.stdout.length > 0) {
      onChunk(buffered.stdout);
    }
    return { status: buffered.status, stderr: buffered.stderr };
  }

  runUserGit?(args: string[], opts: ProcRunOpts): ProcResult {
    return this.inner.runUserGit ? this.inner.runUserGit(args, opts) : this.inner.run(args, opts);
  }

  private serveLsFilesS(args: string[], opts: ProcRunOpts): ProcResult {
    const listed = gitLsFilesSFromIndex(opts.cwd);
    if (listed) {
      return listed;
    }
    this.warn("soda: grits: ls-files -s: index unreadable\n");
    return this.inner.run(args, opts);
  }

  private async runPal(
    slot: string,
    context: GritsPalContext,
    args: readonly string[],
  ): Promise<ProcResult | null> {
    const fn = this.git[slot];
    if (!isRuntimeFunction(fn)) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}\n`);
      return null;
    }
    try {
      // SAFETY: isRuntimeFunction accepted this slot from the published git PAL.
      const slotFn = fn as (context?: GritsPalContext) => Promise<string>;
      return palResult(await slotFn(context));
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      this.warn(`soda: grits: ${slot}: ${message}\n`);
      return null;
    }
  }

  private runPalSync(
    slot: string,
    context: GritsPalContext,
    args: readonly string[],
    opts: ProcRunOpts,
  ): ProcResult | null {
    if (!this.gritsModuleUrl) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}\n`);
      return null;
    }
    try {
      return realGritsSlotRun(this.gritsModuleUrl, slot, context, opts);
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      this.warn(`soda: grits: ${slot}: ${message}\n`);
      return null;
    }
  }
}

/** Wrap the active backend so git argv prefers grits. Restores inner on dispose. */
export function installGritsGitBackend(
  git: GritsGit,
  warn: (line: string) => void,
  gritsModuleUrl?: string,
): () => void {
  const inner = requireGitBackend();
  if (inner instanceof GritsGitBackend) {
    return () => undefined;
  }
  setGitBackend(new GritsGitBackend(inner, git, warn, gritsModuleUrl));
  return () => {
    setGitBackend(inner);
  };
}
