import type { SdClient, SdResult, StatusSummary } from "../sd/types.ts";

export interface CallMeasurement {
  name: string;
  durationMs: number;
}

export function diagnosticsReport(
  capability: Awaited<ReturnType<SdClient["checkCapabilities"]>>,
  status: SdResult<StatusSummary & { hasWorkToSubmit: boolean }>,
  calls: CallMeasurement[],
) {
  const source = capability.diagnostics.executable
    ? capability.diagnostics
    : status.diagnostics;
  return {
    executable: source.executable,
    cliVersion: capability.ok ? capability.data.cliVersion : undefined,
    capabilityOk: capability.ok,
    capabilityFailure: capability.ok ? undefined : capability.failure,
    status: status.ok ? status.data : undefined,
    statusFailure: status.ok ? undefined : status.failure,
    calls: [...calls],
  };
}
