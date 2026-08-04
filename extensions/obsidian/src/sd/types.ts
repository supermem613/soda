export type SdFailureKind = "setup" | "version" | "conflict" | "blocked" | "unknown";

export interface SdFailure {
  kind: SdFailureKind;
  message: string;
  detail: string;
}

export interface SdDiagnostics {
  executable: string;
  args: string[];
  rawFirstLine: string;
}

export type SdResult<T> =
  | { ok: true; data: T; diagnostics: SdDiagnostics }
  | { ok: false; failure: SdFailure; diagnostics: SdDiagnostics };

export interface ProcessCommand {
  executable: string;
  args: string[];
  cwd: string;
}

export interface ProcessOutput {
  status: number | null;
  stdout: string;
  stderr: string;
  error?: Error;
}

export type ProcessRunner = (command: ProcessCommand) => Promise<ProcessOutput>;

export interface SdClientOptions {
  cwd: string;
  executable?: string;
  platform?: NodeJS.Platform;
  homedir?: string;
  pathExists?: (filePath: string) => boolean;
  runner?: ProcessRunner;
}

export interface SchemaSummary {
  schemaVersion: number;
  cliVersion: string;
  commandPaths: string[][];
}

export interface StatusSummary {
  repoRoot: string;
  initialized: boolean;
  clean: boolean;
  opened: number;
  defaultOpened: number;
  changelists: number;
  blockedSubmit?: string[];
  conflicts: number;
  ahead: number;
  behind: number;
}

export interface SdClient {
  checkCapabilities(): Promise<SdResult<{ cliVersion: string }>>;
  status(): Promise<SdResult<StatusSummary & { hasWorkToSubmit: boolean }>>;
  submit(description: string): Promise<SdResult<unknown>>;
  sync(): Promise<SdResult<unknown>>;
}
