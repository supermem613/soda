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
 
  export interface RunnerRoutingOptions {
    mode?: "ci" | "default" | "prod" | null;
    pal?: "memory" | "production" | null;
    precompiled?: boolean;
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

  export function nodeTestConcurrencyFlag(file: string): "--test-concurrency=false" | "--test-concurrency=true";
  export function resolveRouting(opts: RunnerRoutingOptions, env?: NodeJS.ProcessEnv): {
    label: string;
    palFor(file: string): "memory" | "production";
  };
  export function filterRunnableFiles(files: readonly string[], opts: RunnerRoutingOptions, platform?: NodeJS.Platform): string[];
  export function runRunnerInProcess(args?: readonly string[], options?: RunnerOptions): Promise<RunnerResult>;
}
