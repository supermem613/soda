import type { SdGlobalOpts } from "../domain/types.js";
import { registerPrompt } from "../commands/prompt.js";
import { createRouteProgram, parseRouteProgram } from "../cli/route-runner.js";

export async function runCliRoute(_globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();
  program
    .command("prompt")
    .description("Prompt-safe soda-native summary for shell integrations")
    .action(registerPrompt());

  await parseRouteProgram(program, remaining);
}
