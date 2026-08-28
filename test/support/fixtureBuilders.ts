import type { GitBackend } from "../../src/platform/proc.js";
import {
  appendFileSync,
  cpSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  recordWorktreeMutation,
  registerContractCoverageResetListener,
  withFixtureBuilder,
} from "./contractCoverage.js";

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

const builtRoots = new Map<BuilderName, string>();
const seededRoots = new WeakMap<GitBackend, Map<BuilderName, string>>();
const cacheDirectories = new Set<string>();
let cacheCleanupRegistered = false;

// The unseeded root belongs to the session that built and attributed it, so only
// a coverage reset may clear it; ordinary constructions must reuse it throughout
// the test file so the cache does not disappear before that session ends.
registerContractCoverageResetListener(() => {
  builtRoots.clear();
  cacheDirectories.clear();
});

function registerCacheCleanup(): void {
  if (cacheCleanupRegistered) {
    return;
  }
  cacheCleanupRegistered = true;
  process.once("exit", () => {
    const removeOptions = {
      recursive: true,
      force: true,
      maxRetries: 10,
      retryDelay: 100,
    } as const;
    for (const directory of cacheDirectories) {
      try {
        rmSync(directory, removeOptions);
      } catch {
        // Cache cleanup is best-effort so a locked Windows directory cannot fail a test file.
      }
    }
  });
}

function createCacheDirectory(builderName: BuilderName): string {
  const directory = mkdtempSync(
    join(tmpdir(), `soda-fixture-root-cache-${builderName}-`),
  );
  cacheDirectories.add(directory);
  registerCacheCleanup();
  return directory;
}

function builderDefinition(name: string): [BuilderName, FixtureBuilderDefinition] {
  if (!Object.hasOwn(BUILDERS, name)) {
    throw new Error(`unknown fixture builder: ${name}`);
  }
  const builderName = /* SAFETY: asserted as BuilderName. */ name as BuilderName;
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
  let roots = builtRoots;
  if (builder.seeded !== false) {
    roots = seededRoots.get(ctx.backend) ?? new Map();
    seededRoots.set(ctx.backend, roots);
  }

  withFixtureBuilder(builderName, () => {
    const builtRoot = roots.get(builderName);
    if (builtRoot) {
      if (builder.seeded === false) {
        cpSync(builtRoot, ctx.repoRoot, { recursive: true });
        recordWorktreeMutation(ctx.repoRoot, `root-clone:${builderName}`);
      } else {
        const cloner = /* SAFETY: asserted as RepoStateCloner. */ ctx.backend as RepoStateCloner;
        cloner.cloneRepoState(builtRoot, ctx.repoRoot);
      }
      return;
    }

    const buildRoot =
      builder.seeded === false
        ? createCacheDirectory(builderName)
        : ctx.repoRoot;
    const buildContext =
      buildRoot === ctx.repoRoot ? ctx : { ...ctx, repoRoot: buildRoot };
    let spawnCount = 0;
    const run = (args: readonly string[]): void => {
      spawnCount += 1;
      runGit(buildContext, args);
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
      const configPath = join(buildContext.repoRoot, ".git", "config");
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
    if (builder.seeded === false) {
      roots.set(builderName, buildContext.repoRoot);
      cpSync(buildContext.repoRoot, ctx.repoRoot, { recursive: true });
      recordWorktreeMutation(ctx.repoRoot, `root:${builderName}`);
    } else {
      roots.set(builderName, ctx.repoRoot);
    }
  });
}
