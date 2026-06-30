import type { SdGlobalOpts } from "../domain/types.js";

/**
 * SD-style argv preprocessor. Commander throws on `-ztag` (treats it as
 * `-z tag`), so we strip SD-specific global flags before handing the rest to
 * commander.
 *
 * soda is JSON-only: there are no output-format flags. Every command emits
 * JSON; `--help` / usage screens are the only text surface and come from
 * commander directly. Any leftover `--text` / `-ztag` / `-Mj` / `-G` is no
 * longer recognized and commander rejects it as an unknown option.
 *
 * Recognized global flags (subset implemented today):
 *   -u <user>   user override
 *   -P <pass>   password
 *   -M <n>      max results
 *   -Z          verbose
 *
 * Command-local `-c <cl>` (changelist number) on commands like opened/revert/
 * submit is NOT stripped here — those are parsed per-command.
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
  // Agent-first and JSON-only: there is no human output format. Every command
  // emits JSON. `--help` / usage screens are the sole text surface and are
  // produced by commander, not here.
  const globals: SdGlobalOpts = {};
  const remaining: string[] = [];

  let i = 0;
  while (i < argv.length) {
    const a = argv[i];

    if (a === "-Z") {
      globals.verbose = true;
      i += 1;
      continue;
    }

    // Internal: marks this process as the detached `sd vdiff` serving worker.
    // Stripped here so commander never sees it and the registry/CLI parity stays
    // clean; the parent sets it on the re-spawn so the worker does not re-detach.
    if (a === "--__vdiff-detach-worker") {
      globals.vdiffDetachWorker = true;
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
