export interface ManifestOracleCommandResult {
  args: string[];
  status: number;
  stdout: string;
  stderr: string;
}

export interface ManifestOracleContext {
  repoRoot: string;
  metadata: {
    platform: NodeJS.Platform;
    gitVersion: string;
  };
  writeFile(relativePath: string, content: string): void;
  readFile(relativePath: string): string;
  runCommand(args: string[], opts?: { stdin?: string }): ManifestOracleCommandResult;
  runUserCommand(args: string[], opts?: { stdin?: string }): ManifestOracleCommandResult;
}

export type ManifestOracleHandlersFactory = (
  context: ManifestOracleContext,
  commands: ManifestOracleCommandResult[],
) => Record<string, () => void | Promise<void>>;
