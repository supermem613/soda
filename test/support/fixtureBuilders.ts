import type { GitBackend } from "../../src/platform/proc.js";
import { appendFileSync, cpSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { recordWorktreeMutation, withFixtureBuilder } from "./contractCoverage.js";

export interface FixtureBuilderContext {
  readonly repoRoot: string;
  readonly backend: GitBackend;
}

export interface FixtureBuilderDefinition {
  readonly name: string;
  readonly seedFileName?: string;
  readonly commitMessage?: string;
  readonly identity: {
    readonly name: string;
    readonly email: string;
  };
  readonly gitPrefix: readonly (readonly string[])[];
  readonly configEntries?: readonly (readonly [string, string])[];
  readonly seeded?: boolean;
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
  /**
   * Root fixtures for the real-git contract lane. Both disable git's background
   * housekeeping: on Windows, detached maintenance and gc processes outlive the
   * command that triggered them and keep the fixture directory open, so teardown
   * then fails to remove it with EPERM and reports a passing contract as failed.
   * These entries must survive any future edit to these builders.
   */
  "real-root-default": {
    name: "real-root-default",
    identity: {
      name: "Contract Card",
      email: "contract@example.com",
    },
    gitPrefix: [["init", "-q"]],
    configEntries: [
      ["maintenance.auto", "false"],
      ["gc.auto", "0"],
    ],
    seeded: false,
    spawnBudget: 1,
  },
  "real-root-autocrlf": {
    name: "real-root-autocrlf",
    identity: {
      name: "Contract Card",
      email: "contract@example.com",
    },
    gitPrefix: [["init", "-q"]],
    configEntries: [
      ["core.autocrlf", "true"],
      ["maintenance.auto", "false"],
      ["gc.auto", "0"],
    ],
    seeded: false,
    spawnBudget: 1,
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

export function rootNameForGitConfig(
  gitConfig?: Record<string, string>,
): "real-root-default" | "real-root-autocrlf" {
  if (!gitConfig || Object.keys(gitConfig).length === 0) {
    return "real-root-default";
  }
  if (
    Object.keys(gitConfig).length === 1 &&
    gitConfig["core.autocrlf"] === "true"
  ) {
    return "real-root-autocrlf";
  }
  throw new Error(
    `unknown canonical root for gitConfig keys ${Object.keys(gitConfig).join(", ")}; declare a canonical root in test/support/fixtureBuilders.ts`,
  );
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
      if (builder.seeded === false) {
        cpSync(builtRoot, ctx.repoRoot, { recursive: true });
        recordWorktreeMutation(ctx.repoRoot, `root-clone:${builderName}`);
      } else {
        const cloner = ctx.backend as RepoStateCloner;
        cloner.cloneRepoState(builtRoot, ctx.repoRoot);
      }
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
    if (builder.seeded !== false) {
      writeFileSync(join(ctx.repoRoot, builder.seedFileName!), "hello\n", "utf8");
      recordWorktreeMutation(ctx.repoRoot, `seed:${builder.seedFileName}`);
      run(["add", builder.seedFileName!]);
      run([
        "-c",
        `user.name=${builder.identity.name}`,
        "-c",
        `user.email=${builder.identity.email}`,
        "commit",
        "-m",
        builder.commitMessage!,
      ]);
    } else {
      const configPath = join(ctx.repoRoot, ".git", "config");
      mkdirSync(dirname(configPath), { recursive: true });
      const entries = [
        ["user.name", builder.identity.name],
        ["user.email", builder.identity.email],
        ...(builder.configEntries ?? []),
      ];
      appendFileSync(
        configPath,
        entries
          .map(([key, value]) => {
            const parts = key.split(".");
            const section = parts[0];
            const name = parts[parts.length - 1];
            const subsection = parts.slice(1, -1).join(".");
            const header = subsection
              ? `[${section} "${subsection}"]`
              : `[${section}]`;
            const quoted = value
              .replace(/\\/g, "\\\\")
              .replace(/"/g, '\\"')
              .replace(/\n/g, "\\n")
              .replace(/\t/g, "\\t");
            return `${header}\n\t${name} = "${quoted}"\n`;
          })
          .join(""),
        "utf8",
      );
      recordWorktreeMutation(ctx.repoRoot, `root:${builderName}`);
    }

    if (spawnCount !== builder.spawnBudget) {
      throw new Error(
        `${builderName} used ${spawnCount} git spawns; expected ${builder.spawnBudget}`,
      );
    }
    roots?.set(builderName, ctx.repoRoot);
  });
}
