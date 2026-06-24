import type { SdGlobalOpts } from "../domain/types.js";
import { doctorCommand } from "../commands/doctor.js";
import { schemaCommand } from "../commands/schema.js";
import { updateCommand } from "../commands/update.js";
import { registerConfig } from "../commands/config.js";
import { createRouteProgram, parseRouteProgram, VERSION } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("doctor")
    .description("Health check: verify environment and configuration")
    .action(() => doctorCommand());

  program
    .command("schema [path...]")
    .description("Emit the machine-readable command catalog")
    .option("--summary", "Return only version, command count, and command paths")
    .action((pathArgs: string[] | undefined, opts: { summary?: boolean }) => schemaCommand(pathArgs ?? [], opts, VERSION));

  program
    .command("update")
    .description("Self-update: git pull, npm install, and rebuild sd")
    .action(() => updateCommand());

  program
    .command("config [op] [args...]")
    .description("Get, set, list, and import soda configuration")
    .option("--profile", "use the user profile config (~/.sd/config.json)")
    .option("--user", "alias for --profile")
    .option("--workspace", "use the current workspace config (<repo>/.sd/config.json)")
    .option("--repo", "alias for --workspace")
    .option("--show-origin", "include the source scope and file for values")
    .action(registerConfig(globals));

  await parseRouteProgram(program, remaining);
}
