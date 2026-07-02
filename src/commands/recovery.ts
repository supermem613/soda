import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { runCommand, runMutatingCommand } from "../runtime.js";
import { exportState, importState } from "./stateArchive.js";
import { scanRecoveryArtifacts } from "./recoveryScan.js";

interface RecoveryOptions {
  output?: string;
  from?: string;
}

export function registerRecovery(globals: SdGlobalOpts) {
  return async (op: string | undefined, opts: RecoveryOptions) => {
    switch (op ?? "scan") {
      case "export":
        return runCommand("recovery", globals, (ctx) => exportState(ctx, opts.output, "recovery"));
      case "import":
        return runMutatingCommand("recovery", globals, "importing soda recovery state", (ctx) => importState(ctx, opts.from, "recovery"));
      case "scan":
        return runCommand("recovery", globals, async (ctx) => new StructuredResult("recovery", scanRecoveryArtifacts(ctx)));
      default:
        throw new SodaError({ sdMessage: `soda: unknown recovery operation "${op}".`, hint: "Use one of: export, import, scan." });
    }
  };
}
