import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { strict as assert } from "node:assert";
import type { CommandResult, GitBackend, ProcResult, ProcRunOpts } from "../../../src/platform/proc.js";
import { installRunnerGitBackend } from "../../support/testBackend.js";
import { removeTempDir } from "../../support/temp.js";

export type GitCardBackendKind = "real-git" | "memory";

export interface GitCardBackendAdapter {
  kind: GitCardBackendKind;
  run(args: string[], opts: ProcRunOpts): ProcResult;
  init(repoRoot: string, opts: ProcRunOpts): CommandResult;
  readHead(repoRoot: string): { sha: string | null; ref: string | null };
}

export interface GitCardCommandSpec {
  args: string[];
  stdin?: string;
  expectStatus?: number;
}

export interface GitCardSideEffectAssertion {
  name: string;
  assert: (ctx: GitCardRunContext) => void | Promise<void>;
}

export interface GitCardDefinition {
  name: string;
  setup?: (ctx: GitCardRunContext) => void | Promise<void>;
  commands: GitCardCommandSpec[];
  sideEffects?: GitCardSideEffectAssertion[];
}

export interface GitCommandResult {
  args: string[];
  status: number;
  stdout: string;
  stderr: string;
}

export interface GitCardMetadata {
  backend: GitCardBackendKind;
  platform: NodeJS.Platform;
  gitVersion?: string;
}

export interface GitCardRunContext {
  repoRoot: string;
  metadata: GitCardMetadata;
  writeFile(relativePath: string, content: string): void;
  readFile(relativePath: string): string;
  runCommand(args: string[], opts?: { stdin?: string }): GitCommandResult;
}

export interface GitCardRunResult {
  cardName: string;
  backend: GitCardBackendKind;
  metadata: GitCardMetadata;
  commands: GitCommandResult[];
}

function createTempDir(prefix: string): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

function toCommandResult(result: ProcResult, args: string[]): GitCommandResult {
  return {
    args,
    status: result.status,
    stdout: result.stdout.toString("utf8"),
    stderr: result.stderr,
  };
}

function createAdapter(kind: GitCardBackendKind): GitCardBackendAdapter {
  const backend = installRunnerGitBackend(kind === "real-git" ? "production" : "memory") as GitBackend;
  return {
    kind,
    run(args: string[], opts: ProcRunOpts): ProcResult {
      return backend.run(args, opts);
    },
    init(repoRoot: string, opts: ProcRunOpts): CommandResult {
      const initImpl = backend.init;
      if (!initImpl) {
        throw new Error(`backend ${kind} does not support init`);
      }
      return initImpl.call(backend, repoRoot, opts);
    },
    readHead(repoRoot: string): { sha: string | null; ref: string | null } {
      return backend.readHead(repoRoot);
    },
  };
}

function captureRealGitVersion(adapter: GitCardBackendAdapter, repoRoot: string): string | undefined {
  const result = adapter.run(["--version"], { cwd: repoRoot });
  if (result.status !== 0) {
    return undefined;
  }
  const output = result.stdout.toString("utf8").trim();
  return output || undefined;
}

function createRunContext(repoRoot: string, adapter: GitCardBackendAdapter, metadata: GitCardMetadata): GitCardRunContext {
  const runCommand = (args: string[], opts?: { stdin?: string }): GitCommandResult => {
    const procResult = adapter.run(args, {
      cwd: repoRoot,
      stdin: opts?.stdin ? Buffer.from(opts.stdin, "utf8") : undefined,
    });
    return toCommandResult(procResult, args);
  };

  return {
    repoRoot,
    metadata,
    writeFile(relativePath: string, content: string): void {
      const absPath = path.join(repoRoot, relativePath);
      fs.mkdirSync(path.dirname(absPath), { recursive: true });
      fs.writeFileSync(absPath, content, "utf8");
    },
    readFile(relativePath: string): string {
      return fs.readFileSync(path.join(repoRoot, relativePath), "utf8");
    },
    runCommand,
  };
}

export async function runGitCard(card: GitCardDefinition, adapter: GitCardBackendAdapter): Promise<GitCardRunResult> {
  const repoRoot = createTempDir(`git-card-${adapter.kind}-`);
  try {
    const initResult = adapter.init(repoRoot, { cwd: repoRoot });
    assert.equal(initResult.status, 0, `git init should succeed for ${adapter.kind}`);

    const metadata: GitCardMetadata = {
      backend: adapter.kind,
      platform: process.platform,
      gitVersion: adapter.kind === "real-git" ? captureRealGitVersion(adapter, repoRoot) : undefined,
    };

    const ctx = createRunContext(repoRoot, adapter, metadata);
    if (card.setup) {
      await card.setup(ctx);
    }

    const commands: GitCommandResult[] = [];
    for (const command of card.commands) {
      const result = ctx.runCommand(command.args, { stdin: command.stdin });
      commands.push(result);
      const expectedStatus = command.expectStatus ?? 0;
      assert.equal(result.status, expectedStatus, `${card.name} command ${command.args.join(" ")} should exit ${expectedStatus}`);
    }

    for (const sideEffect of card.sideEffects ?? []) {
      await sideEffect.assert(ctx);
    }

    return {
      cardName: card.name,
      backend: adapter.kind,
      metadata,
      commands,
    };
  } finally {
    removeTempDir(repoRoot);
  }
}

export async function runGitCardAgainstBackends(card: GitCardDefinition): Promise<GitCardRunResult[]> {
  const results = [
    await runGitCard(card, createAdapter("real-git")),
    await runGitCard(card, createAdapter("memory")),
  ];
  return results;
}
