import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";

/**
 * SD-style argv preprocessor. Commander throws on multi-letter short flags, so
 * we strip recognized globals and enforce the public single-letter flag contract
 * before handing the rest to commander.
 *
 * Public argv contract (matrix v5, hard-cut, no legacy dual-accept):
 *   - public flags are single-letter only (`-x`)
 *   - reject `^--[A-Za-z]` and multi-char `-[A-Za-z]…` with EFLAG
 *   - bare `--` remains end-of-options and stops further flag inspection
 *   - globals: `-z` perf, `-Z` verbose; sidequest reserves `-z <paths...>` for sparse paths
 *
 * Command-local single-letter flags (for example `-c <cl>`) are left alone.
 */

export interface ParseResult {
  globals: SdGlobalOpts;
  remaining: string[];
}

function rejectPublicFlag(token: string): never {
  throw new SodaError({
    sdMessage: `soda: public flag ${token} is not allowed. Use a single-letter flag.`,
    code: "EFLAG",
    hint: "Matrix v5: no --name and no multi-character -word public flags.",
  });
}

export function preprocessArgv(argv: string[]): ParseResult {
  const globals: SdGlobalOpts = {};
  const remaining: string[] = [];

  let i = 0;
  let endOfOptions = false;
  while (i < argv.length) {
    const a = argv[i];

    if (endOfOptions) {
      remaining.push(a);
      i += 1;
      continue;
    }

    if (a === "--") {
      remaining.push(a);
      endOfOptions = true;
      i += 1;
      continue;
    }

    if (a === "-z" && argv[0] !== "sidequest") {
      globals.perfEnabled = true;
      i += 1;
      continue;
    }

    if (a === "-Z") {
      globals.verbose = true;
      i += 1;
      continue;
    }

    // Internal worker markers are not public options. They are passed to the
    // vdiff route's direct worker path and must survive this boundary.
    if (/^--__[A-Za-z0-9-]+$/.test(a)) {
      remaining.push(a);
      i += 1;
      continue;
    }

    // Public double-dash names are rejected (help/version stay commander -h/-V only).
    if (/^--[A-Za-z]/.test(a)) {
      rejectPublicFlag(a);
    }

    // Multi-character single-dash public flags are rejected (single letter only).
    if (/^-[A-Za-z][A-Za-z0-9]+$/.test(a)) {
      rejectPublicFlag(a);
    }

    remaining.push(a);
    i += 1;
  }

  return { globals, remaining };
}
