import type { GitBackend } from "../../src/platform/proc.js";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { recordWorktreeMutation, withFixtureBuilder } from "./contractCoverage.js";

export interface FixtureBuilderContext {
  readonly repoRoot: string;
  readonly backend: GitBackend;
}

export interface FixtureBuilderDefinition {
  readonly name: string;
  readonly seedFileName: string;
  readonly commitMessage: string;
  readonly identity: {
    readonly name: string;
    readonly email: string;
  };
  readonly gitPrefix: readonly (readonly string[])[];
  readonly spawnBudget: number;
}

export const BUILDERS = {
  "bare-init": {
    name: "bare-init",
    seedFileName: "hello.txt",
    commitMessage: "initial",
    identity: {
      name: "Contract Card",
      email: "contract@example.com",
    },
    gitPrefix: [["init", "-q"]],
    spawnBudget: 3,
  },
  "identity-config": {
    name: "identity-config",
    seedFileName: "hello.txt",
    commitMessage: "initial",
    identity: {
      name: "Contract Card",
      email: "contract@example.com",
    },
    gitPrefix: [
      ["init"],
      ["config", "--local", "user.name", "Contract Card"],
      ["config", "--local", "user.email", "contract@example.com"],
    ],
    spawnBudget: 5,
  },
} as const satisfies Record<string, FixtureBuilderDefinition>;

type BuilderName = keyof typeof BUILDERS;
type RepoStateCloner = GitBackend & {
  cloneRepoState(fromRoot: string, toRoot: string): void;
};

const builtRoots = new WeakMap<GitBackend, Map<BuilderName, string>>();

function builderDefinition(name: string): [BuilderName, FixtureBuilderDefinition] {
  if (!Object.hasOwn(BUILDERS, name)) {
    throw new Error(`unknown fixture builder: ${name}`);
  }
  const builderName = name as BuilderName;
  return [builderName, BUILDERS[builderName]];
}

function runGit(ctx: FixtureBuilderContext, args: readonly string[]): void {
  const result = ctx.backend.run([...args], { cwd: ctx.repoRoot });
  if (result.status !== 0) {
    throw new Error(`fixture git command failed: ${args.join(" ")}: ${result.stderr}`);
  }
}

export function buildFixture(name: string, ctx: FixtureBuilderContext): void {
  const [builderName, builder] = builderDefinition(name);
  let roots = builtRoots.get(ctx.backend);
  if (!roots) {
    roots = new Map();
    builtRoots.set(ctx.backend, roots);
  }

  withFixtureBuilder(builderName, () => {
    const builtRoot = roots?.get(builderName);
    if (builtRoot) {
      const cloner = ctx.backend as RepoStateCloner;
      cloner.cloneRepoState(builtRoot, ctx.repoRoot);
      return;
    }

    let spawnCount = 0;
    const run = (args: readonly string[]): void => {
      spawnCount += 1;
      runGit(ctx, args);
    };

    for (const prefix of builder.gitPrefix) {
      run(prefix);
    }
    writeFileSync(join(ctx.repoRoot, builder.seedFileName), "hello\n", "utf8");
    recordWorktreeMutation(ctx.repoRoot, `seed:${builder.seedFileName}`);
    run(["add", builder.seedFileName]);
    run([
      "-c",
      `user.name=${builder.identity.name}`,
      "-c",
      `user.email=${builder.identity.email}`,
      "commit",
      "-m",
      builder.commitMessage,
    ]);

    if (spawnCount !== builder.spawnBudget) {
      throw new Error(
        `${builderName} used ${spawnCount} git spawns; expected ${builder.spawnBudget}`,
      );
    }
    roots?.set(builderName, ctx.repoRoot);
  });
}
