declare module "*.mjs" {
  export interface RunnerOptions {
    envOverrides?: NodeJS.ProcessEnv;
    log?: (...args: readonly unknown[]) => void;
    error?: (...args: readonly unknown[]) => void;
    writeStdout?: (chunk: string | Uint8Array) => boolean;
    writeStderr?: (chunk: string | Uint8Array) => boolean;
    discoverFiles?: (patterns: readonly string[]) => readonly string[];
    runFileInProcess?: (file: string, opts: unknown, env: NodeJS.ProcessEnv) => Promise<RunnerFileResult>;
  }

  export interface RunnerResult {
    status: number;
  }
 
  export interface RunnerTestTiming {
    file: string;
    name: string;
    durationMs: number;
    status: "pass" | "fail";
  }

  export interface RunnerFileResult {
    file: string;
    stdout: string;
    code: number;
    tests: number;
    pass: number;
    fail: number;
    testTimings: readonly RunnerTestTiming[];
    durationMs: number;
  }

  export interface RoutingOptions {
    mode?: "default" | "ci" | "prod" | null;
    pal?: "memory" | "production" | null;
    precompiled?: boolean;
  }

  export interface ContractCeilingRaise {
    spawns: number;
    date: string;
    reason: string;
    approver: string;
  }

  export interface ContractSpawnBudget {
    laneSpawnBaseline?: number;
    ceilingRaises?: readonly ContractCeilingRaise[];
  }

  export function effectiveLaneCeiling(contractCfg?: ContractSpawnBudget): {
    baseline: number;
    raised: number;
    ceiling: number;
  };
  export function resolveRouting(opts?: RoutingOptions, env?: NodeJS.ProcessEnv): {
    palFor(file: string): "memory" | "production";
  };
  export function filterRunnableFiles(files: readonly string[], opts?: RoutingOptions, platform?: NodeJS.Platform): string[];
  export function exclusiveFilePaths(): string[];
  export function runRunnerInProcess(args?: readonly string[], options?: RunnerOptions): Promise<RunnerResult>;
  export function main(argv?: string[]): number;
}
