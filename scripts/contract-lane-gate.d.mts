export interface LaneGateSummary {
  totalCalls: number;
  unrecordedSpawns?: number;
}

export interface LaneGateTestResult {
  name: string;
  status: string;
}

export interface LaneGateSetupCall {
  file: string;
  count: number;
}

export interface LaneGateGitCall {
  argv: string[];
  builder?: string | null;
  file?: string;
  count?: number;
}

export interface LaneGateFileResult {
  file: string;
  code?: number;
  fail?: number;
  gitSpawns?: number;
  gitCalls?: LaneGateGitCall[];
}

export interface LaneGateGroup {
  name: string;
  declaredFiles: string[];
  setupCalls: LaneGateSetupCall[];
  unattributedSetupCalls?: LaneGateSetupCall[];
  spawnCount?: number;
}

/**
 * `summary` and `tests` are optional because the gate accepts a spawn-only report
 * that carries just `files`, and normalizes the rest. Declaring them required forced
 * every caller building a partial report to cast through `unknown`.
 */
export interface LaneGateReport {
  summary?: LaneGateSummary;
  tests?: LaneGateTestResult[];
  files?: LaneGateFileResult[];
  groups?: LaneGateGroup[];
}

export interface LaneGateGroupOptions {
  builderScope: string[];
  spawnCap?: number;
  /** Omitted means the cap is 0 whenever requireAttribution is set. */
  unattributedCap?: number;
  requireAttribution?: boolean;
}

export interface LaneGateOptions {
  max: number;
  group?: LaneGateGroupOptions;
}

/**
 * A rejection always carries a diagnostic naming the offending numbers, files, or tests,
 * so a caller never has to re-run an analysis to learn why the lane was rejected.
 */
export interface LaneGateVerdict {
  kind: "accept" | "reject";
  diagnostic: string;
}

export function evaluateLaneGate(report: LaneGateReport, options: LaneGateOptions): LaneGateVerdict;
