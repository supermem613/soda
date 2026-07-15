import type { SdGlobalOpts } from "../domain/types.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { runGlobalCommand } from "../runtime.js";

interface ReportCommandOptions {
  event?: string;
  lastError?: boolean;
  output?: string;
}

export function registerReport(globals: SdGlobalOpts) {
  return async (op?: unknown, opts?: ReportCommandOptions | unknown) => {
    const normalizedOpts = (opts ?? {}) as ReportCommandOptions;
    const opValue = typeof op === "string" && op.trim().length > 0 ? op : undefined;
    const operation = opValue ?? "report";

    const result = new StructuredResult("report", {
      ok: true,
      op: operation,
      event: normalizedOpts.event,
      lastError: normalizedOpts.lastError === true,
      output: normalizedOpts.output,
    });

    await runGlobalCommand("report", globals, async () => result);
  };
}
