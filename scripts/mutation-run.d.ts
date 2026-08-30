export type MutationSpec = {
  id: string;
  sourceFile: string;
  find: string;
  replace: string;
  occurrence?: number | null;
  tests: string[];
  name?: string;
};

export type MutationRunResult = {
  id: string;
  status: "survived" | "killed" | "apply-error" | "rebuild-error" | "run-error";
  error?: string;
  durationMs?: number;
  exitCode?: number;
};

export type ParsedMutants = {
  mode: "inline" | "catalog" | "help";
  catalogPath?: string;
  mutants: MutationSpec[];
};

export type MutationTestTiming = {
  name: string;
  status: string;
};

export type MutationRunnerReport = {
  files: Array<{
    testTimings?: MutationTestTiming[];
  }>;
};

export function isVscodeGeneratedCore(sourceFile: string): boolean;
export function parseRunnerReport(raw: string): MutationRunnerReport;
export function collectReportTimings(report: MutationRunnerReport): MutationTestTiming[];
export function scoreNamedRun(
  name: string | undefined,
  exitCode: number,
  testTimings: Array<{ name: string; status: string }> | undefined,
): { status: "survived" | "killed" | "run-error"; error?: string; exitCode?: number };
export function countOccurrences(source: string, find: string): number;
export function applyExactReplace(
  source: string,
  find: string,
  replace: string,
  occurrence: number | null,
): string;
export function parseArgv(argv: string[]): ParsedMutants;
export function executeMutant(
  mutant: MutationSpec,
  readFile: (file: string) => Promise<string>,
  writeFile: (file: string, contents: string) => Promise<void>,
  rebuild: () => Promise<void>,
  runTests: (tests: string[], name: string | undefined) => Promise<{
    exitCode: number;
    durationMs: number;
    testTimings?: Array<{ name: string; status: string }>;
  }>,
): Promise<MutationRunResult>;
