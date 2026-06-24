import type { SdGlobalOpts } from "../domain/types.js";
import { registerPrompt } from "../commands/prompt.js";

export async function runCliRoute(_globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const extra = remaining.slice(1);
  if (extra.includes("--help") || extra.includes("-h")) {
    process.stdout.write("Usage: sd prompt\n\nPrompt-safe soda-native summary for shell integrations\n");
    return;
  }
  if (extra.length > 0) {
    const arg = extra[0] ?? "";
    process.stdout.write(
      JSON.stringify({ ok: false, command: "sd", error: `soda: unknown option '${arg}'`, hint: "Run 'sd help' for usage." }) + "\n",
    );
    process.exitCode = 1;
    return;
  }

  await registerPrompt()();
}
