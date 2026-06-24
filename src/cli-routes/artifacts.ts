import type { SdGlobalOpts } from "../domain/types.js";
import { registerApply } from "../commands/apply.js";
import { registerMaterialize } from "../commands/materialize.js";
import { registerPack } from "../commands/pack.js";
import { registerVdiff } from "../commands/vdiff.js";
import { createRouteProgram, parseRouteProgram } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("materialize <path>")
    .description("Return base (HEAD) and changelist-owned post-image content for one file")
    .option("-c <cl>", "changelist that owns the file (default: default)")
    .action(registerMaterialize(globals));

  program
    .command("vdiff")
    .description("Serve or write the standalone visual diff surface")
    .option("--from-diff <file>", "render captured sd diff JSON output")
    .option("--stdin", "read captured sd diff JSON output from stdin")
    .option("--bundle <file>", "deprecated alias for --from-diff")
    .option("--html <file>", "write a self-contained HTML artifact and exit")
    .action(registerVdiff(globals));

  program
    .command("pack <change>")
    .description("Pack a changelist into a portable .dpk archive")
    .option("-o <file>", "output .dpk path (default: <cl>.dpk)")
    .action(registerPack(globals));

  program
    .command("apply <file>")
    .description("Apply a .dpk archive into a new pending changelist")
    .option("-f", "bypass base-revision mismatch and overwrite working files")
    .option("-c <cl>", "apply into existing/named pending CL (default: mint new)")
    .action(registerApply(globals));

  await parseRouteProgram(program, remaining);
}
