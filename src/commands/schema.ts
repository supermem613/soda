import { type PlatformHost } from "../platform/host.js";
import { buildSchema } from "../registry.js";

/**
 * `sd schema` is the self-describing catalog, so it is emitted unwrapped rather
 * than inside the `{ ok, command, data }` envelope. It still carries the
 * `schemaVersion` (from buildSchema) and a `timingMs` so every command surfaces
 * its execution time. timingMs is appended last and is scrubbed by the golden
 * normalizer.
 */
export async function schemaCommand(pathArgs: string[], opts: { summary?: boolean }, cliVersion: string, host: PlatformHost): Promise<void> {
  const catalog = buildSchema(cliVersion, pathArgs, opts.summary ?? false);
  host.out(JSON.stringify({ ...catalog, timingMs: Math.round(performance.now()) }) + "\n");
}
