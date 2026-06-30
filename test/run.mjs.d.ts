declare module "*.mjs" {
  export interface RunnerOptions {
    envOverrides?: NodeJS.ProcessEnv;
    log?: (...args: readonly unknown[]) => void;
    error?: (...args: readonly unknown[]) => void;
    writeStdout?: (chunk: string | Uint8Array) => boolean;
  }

  export interface RunnerResult {
    status: number;
  }

  export function runRunnerInProcess(args?: readonly string[], options?: RunnerOptions): Promise<RunnerResult>;
}
