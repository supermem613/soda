// Durable registry/parser parity guard for the REAL dispatch path.
//
// registry-cli-parity.test.ts diffs the registry against buildProgram() in
// src/cli-main.ts. Most commands are not served by that program: src/cli/dispatch.ts
// routes them to a lazily loaded route program in src/cli-routes/*, and cli-main.ts
// still carries stale duplicate declarations for some of them. That test therefore
// inspects a program the user never reaches. It also only diffs CLI -> registry for
// flags, so a registry flag that no parser declares is invisible to it.
//
// This guard drives classifyCliDispatch, the same seam cli.ts uses, so it reads the
// flags a user can actually pass, and it diffs BOTH directions. A flag `sd schema`
// advertises but no parser accepts is a broken contract for every agent that reads
// the schema, so it must fail the build.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { tmpdir } from "node:os";
import { classifyCliDispatch, loadCliRoute } from "../../src/cli/dispatch.js";
import { runMainCli } from "../../src/cli-main.js";
import { makeCaptureHost } from "../../src/platform/host.js";
import { ExitSignal } from "../../src/platform/host.js";
import { commandSpecs } from "../../src/registry.js";

// commander adds -h/--help to every command and -V/--version to the root; the
// registry models those plus --perf as global flags, not per-command flags.
const GLOBAL_FLAGS = new Set(["-h", "--help", "-V", "--version", "--perf"]);

const topLevelSpecs = commandSpecs.filter((spec) => spec.path.length === 1);

// The parser exposes a command group's flags across the group screen and its
// subcommand screens, and the registry splits them the same way across the
// top-level spec and its subcommand specs. Compare unions so a flag cataloged on
// `shelf restore` is not reported as missing from `shelf`.
function registryFlagsFor(command: string): Set<string> {
  const flags = new Set<string>();
  for (const spec of commandSpecs) {
    if (spec.path[0] !== command) {
      continue;
    }
    for (const flag of spec.input.flags) {
      if (!GLOBAL_FLAGS.has(flag.name)) {
        flags.add(flag.name);
      }
    }
  }
  return flags;
}

// Read the option terms out of a commander help screen. Only an option term line
// starts with exactly two spaces followed by a dash; wrapped description text is
// indented further, and the Commands section starts with a letter. The term is the
// first whitespace-delimited column, so `-c <commit>   show ...` yields `-c`.
function helpFlags(help: string): Set<string> {
  const flags = new Set<string>();
  for (const line of help.split(/\r?\n/)) {
    const match = /^ {2}(-\S.*)$/.exec(line);
    if (!match) {
      continue;
    }
    const term = match[1].split(/\s{2,}/)[0];
    for (const token of term.matchAll(/(?<![\w-])--?[A-Za-z][\w-]*/g)) {
      if (!GLOBAL_FLAGS.has(token[0])) {
        flags.add(token[0]);
      }
    }
  }
  return flags;
}

// Read the subcommand names out of the Commands section of a help screen.
function helpSubcommands(help: string): string[] {
  const section = help.split(/^Commands:$/m)[1];
  if (!section) {
    return [];
  }
  const names: string[] = [];
  for (const line of section.split(/\r?\n/)) {
    const match = /^ {2}([a-z][\w-]*)/.exec(line);
    if (match && match[1] !== "help") {
      names.push(match[1]);
    }
  }
  return names;
}

// Run `sd <args> --help` through the real dispatch and return what the parser
// printed. Help is text-exempt and goes to stderr; the host exit is an ExitSignal.
async function helpScreen(args: string[]): Promise<string> {
  const capture = makeCaptureHost({ homeDir: tmpdir() });
  const dispatch = classifyCliDispatch([...args, "--help"]);
  const globals = { ...dispatch.globals, host: capture.host };
  try {
    if (dispatch.kind === "route") {
      const { runCliRoute } = await loadCliRoute(dispatch.route);
      await runCliRoute(globals, dispatch.remaining);
    } else {
      await runMainCli(globals, dispatch.remaining);
    }
  } catch (err) {
    if (!(err instanceof ExitSignal)) {
      throw err;
    }
  }
  const help = capture.stderr();
  assert.ok(help.includes("Usage:"), `no help screen captured for sd ${args.join(" ")}`);
  return help;
}

// The parser exposes a command group's flags across the group screen and every
// nested subcommand screen, and the registry splits them the same way across the
// top-level spec and its subcommand specs. Compare unions so a flag cataloged on
// `shelf restore` is not reported as missing from `shelf`.
//
// Returns null when the command renders its own help from the registry instead of
// from commander. Those screens are generated FROM the registry, so reading them
// back proves nothing about the parser. Checking those commands needs structural
// access to the route Command objects, which no module exports today.
async function parserFlagsFor(path: string[]): Promise<Set<string> | null> {
  const help = await helpScreen(path);
  if (!/^Options:$/m.test(help)) {
    return null;
  }
  const flags = helpFlags(help);
  for (const sub of helpSubcommands(help)) {
    for (const flag of (await parserFlagsFor([...path, sub])) ?? []) {
      flags.add(flag);
    }
  }
  return flags;
}

describe("registry / parser surface parity on the real dispatch path", () => {
  it("accepts every flag the registry advertises", async () => {
    const phantom: string[] = [];
    for (const spec of topLevelSpecs) {
      const command = spec.path[0];
      const parserFlags = await parserFlagsFor([command]);
      if (!parserFlags) {
        continue;
      }
      for (const flag of registryFlagsFor(command)) {
        if (!parserFlags.has(flag)) {
          phantom.push(`${command}: registry advertises ${flag} but no parser declares it`);
        }
      }
    }
    assert.deepEqual(phantom, [], `registry flags 'sd schema' advertises that the CLI rejects: ${phantom.join("; ")}`);
  });

  it("catalogs every flag the real parser accepts", async () => {
    const gaps: string[] = [];
    for (const spec of topLevelSpecs) {
      const command = spec.path[0];
      const registryFlags = registryFlagsFor(command);
      for (const flag of (await parserFlagsFor([command])) ?? []) {
        if (!registryFlags.has(flag)) {
          gaps.push(`${command}: parser accepts ${flag} but the registry omits it`);
        }
      }
    }
    assert.deepEqual(gaps, [], `CLI options absent from src/registry.ts: ${gaps.join("; ")}`);
  });
});
