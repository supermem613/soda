import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { strict as assert } from "node:assert";
import type { ProcResult } from "../../../src/platform/proc.js";
import { requireGitBackend } from "../../../src/platform/proc.js";
import { removeTempDir } from "../../support/temp.js";
import { recordWorktreeMutation } from "../../support/testBackend.js";
import type { ContractManifestContract } from "../dsl/manifest.js";
import { runManifestContract, type ManifestStepHandlers } from "../dsl/runtime.js";

// This harness is for production-only git card-runner contracts. It exercises
// the production git backend directly and intentionally avoids the MemoryPal
// test repository harness.

export interface GitCardCommandSpec {
  args: string[];
  stdin?: string;
  expectStatus?: number;
  user?: boolean;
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
  platform: NodeJS.Platform;
  gitVersion: string;
}

export interface GitCardRunContext {
  repoRoot: string;
  metadata: GitCardMetadata;
  writeFile(relativePath: string, content: string): void;
  readFile(relativePath: string): string;
  runCommand(args: string[], opts?: { stdin?: string }): GitCommandResult;
  runUserCommand(args: string[], opts?: { stdin?: string }): GitCommandResult;
}

export interface GitCardRunResult {
  cardName: string;
  metadata: GitCardMetadata;
  commands: GitCommandResult[];
}

export type GitManifestHandlersFactory = (
  ctx: GitCardRunContext,
  commands: GitCommandResult[],
) => ManifestStepHandlers;

export interface GitManifestRunResult {
  contractId: string;
  metadata: GitCardMetadata;
  completedStepIds: string[];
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

function createRunContext(repoRoot: string, metadata: GitCardMetadata): GitCardRunContext {
  const runCommand = (args: string[], opts?: { stdin?: string }): GitCommandResult => {
    const procResult = requireGitBackend().run(args, {
      cwd: repoRoot,
      stdin: opts?.stdin ? Buffer.from(opts.stdin, "utf8") : undefined,
    });
    return toCommandResult(procResult, args);
  };
  const runUserCommand = (args: string[], opts?: { stdin?: string }): GitCommandResult => {
    const backend = requireGitBackend();
    if (!backend.runUserGit) {
      throw new Error("git contract cards require a production backend for user git");
    }
    const procResult = backend.runUserGit(args, {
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
      recordWorktreeMutation(repoRoot, `write:${relativePath}:${content.length}`);
    },
    readFile(relativePath: string): string {
      return fs.readFileSync(path.join(repoRoot, relativePath), "utf8");
    },
    runCommand,
    runUserCommand,
  };
}

let cachedGitVersion: string | undefined;

function captureGitVersion(): string {
  if (cachedGitVersion) {
    return cachedGitVersion;
  }
  const result = requireGitBackend().run(["--version"], { cwd: process.cwd() });
  assert.equal(result.status, 0, "git --version should run for contract cards");
  cachedGitVersion = result.stdout.toString("utf8").trim();
  return cachedGitVersion;
}

export async function runGitCard(card: GitCardDefinition): Promise<GitCardRunResult> {
  const repoRoot = createTempDir("git-card-");
  try {
    const initResult = requireGitBackend().init?.(repoRoot, { cwd: repoRoot })
      ?? { status: requireGitBackend().run(["init"], { cwd: repoRoot }).status, stdout: "", stderr: "" };
    assert.equal(initResult.status, 0, "git init should succeed for contract cards");

    const metadata: GitCardMetadata = {
      platform: process.platform,
      get gitVersion() {
        return captureGitVersion();
      },
    };

    const ctx = createRunContext(repoRoot, metadata);
    if (card.setup) {
      await card.setup(ctx);
    }

    const commands: GitCommandResult[] = [];
    for (const command of card.commands) {
      const run = command.user ? ctx.runUserCommand : ctx.runCommand;
      const result = run(command.args, { stdin: command.stdin });
      commands.push(result);
      const expectedStatus = command.expectStatus ?? 0;
      assert.equal(result.status, expectedStatus, `${card.name} command ${command.args.join(" ")} should exit ${expectedStatus}`);
    }

    for (const sideEffect of card.sideEffects ?? []) {
      await sideEffect.assert(ctx);
    }

    return {
      cardName: card.name,
      metadata,
      commands,
    };
  } finally {
    removeTempDir(repoRoot);
  }
}

export async function runGitManifestContract(
  contract: ContractManifestContract,
  handlersFactory: GitManifestHandlersFactory,
): Promise<GitManifestRunResult> {
  const repoRoot = createTempDir("git-card-");
  try {
    const metadata: GitCardMetadata = {
      platform: process.platform,
      get gitVersion() {
        return captureGitVersion();
      },
    };

    const ctx = createRunContext(repoRoot, metadata);
    const commands: GitCommandResult[] = [];
    const completedStepIds = await runManifestContract(
      contract,
      handlersFactory(ctx, commands),
      { reviewer: "semantic-review" },
    );

    return {
      contractId: contract.id,
      metadata,
      completedStepIds,
      commands,
    };
  } finally {
    removeTempDir(repoRoot);
  }
}
