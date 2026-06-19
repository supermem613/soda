import type { OutputFormat, SdGlobalOpts } from "../domain/types.js";

/**
 * SD-style argv preprocessor. Commander throws on `-ztag` (treats it as
 * `-z tag`), so we strip SD-specific global flags and output-format flags
 * before handing the rest to commander.
 *
 * Recognized global flags (subset implemented today):
 *   --text      output format: SD-style text (the human bypass; default is
 *               JSON, so this opts back into text)
 *   -ztag       output format: tagged
 *   -Mj         output format: JSON
 *   -G          output format: Python marshal (recognized for compatibility,
 *               currently emits SodaError; full support is a planned follow-up)
 *   --json      our own JSON output flag (consistent with doctor/schema)
 *   -c <name>   client (workspace) name [global form only]
 *   -u <user>   user override
 *   -P <pass>   password
 *   -d <dir>    working directory override
 *   -i <ini>    sd.ini path
 *   -M <n>      max results
 *   -Z          verbose
 *
 * Command-local `-c <cl>` (changelist number) on commands like opened/revert/
 * submit is NOT stripped here — those are parsed per-command.
 *
 * `-p` is NOT preprocessed: soda doesn't connect to a server, so the SD-
 * canonical `-p <port>` global has no behavior anyway. Reclaiming the
 * short lets commands use `-p` for their own meaning (e.g. `sd opened -p`
 * for pretty). The old preprocessor variant silently consumed the next
 * token, which broke `sd opened -p -c <cl>` style invocations.
 */

export interface ParseResult {
  globals: SdGlobalOpts;
  remaining: string[];
}

const VALUE_FLAGS = new Set(["-u", "-P", "-M"]);
// Removed: -d (working dir), -i (ini file). These collide with per-command
// flag usage (-d <cl> deletes a CL on change, -d <description> on submit).
// soda doesn't connect to a server, so these globals were ceremony.
// Removed: -p (port). Same rationale, and the short is now used by commands
// (e.g. `sd opened -p` → pretty).

export function preprocessArgv(argv: string[]): ParseResult {
  // Agentic-first default: machine-readable JSON. Humans opt back into the
  // SD-style text rendering with `--text` (or `-ztag` for tagged output).
  const globals: SdGlobalOpts = { outputFormat: "json" };
  const remaining: string[] = [];

  let i = 0;
  while (i < argv.length) {
    const a = argv[i];

    if (a === "--text") {
      globals.outputFormat = "text";
      i += 1;
      continue;
    }
    if (a === "-ztag") {
      globals.outputFormat = "ztag";
      i += 1;
      continue;
    }
    if (a === "-Mj") {
      globals.outputFormat = "json";
      i += 1;
      continue;
    }
    if (a === "--json") {
      globals.outputFormat = "json";
      i += 1;
      continue;
    }
    if (a === "-G") {
      globals.outputFormat = "marshal";
      i += 1;
      continue;
    }
    if (a === "-Z") {
      globals.verbose = true;
      i += 1;
      continue;
    }

    if (VALUE_FLAGS.has(a) && i + 1 < argv.length) {
      const v = argv[i + 1];
      switch (a) {
        case "-u":
          globals.user = v;
          break;
        case "-P":
          globals.password = v;
          break;
        case "-M":
          globals.maxResults = parseInt(v, 10);
          break;
      }
      i += 2;
      continue;
    }

    // Translate SD-style multi-char short flags into commander-friendly
    // long flags. SD allows -Ro, -Si, -Ssh, etc. Commander only accepts
    // single-char short flags. Anything matching ^-[A-Za-z]{2,}$ that
    // wasn't a recognized global above gets a leading dash added.
    if (/^-[A-Za-z][A-Za-z0-9]+$/.test(a)) {
      remaining.push("-" + a);
      i += 1;
      continue;
    }

    remaining.push(a);
    i += 1;
  }

  return { globals, remaining };
}

export function isMachineFormat(fmt: OutputFormat): boolean {
  return fmt === "json" || fmt === "ztag" || fmt === "marshal";
}
