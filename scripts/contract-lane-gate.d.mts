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

export interface LaneGateGroup {
  name: string;
  declaredFiles: string[];
  setupCalls: LaneGateSetupCall[];
}

export interface LaneGateReport {
  summary: LaneGateSummary;
  tests: LaneGateTestResult[];
  groups?: LaneGateGroup[];
}

export interface LaneGateGroupOptions {
  builderScope: string[];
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
