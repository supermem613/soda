// Registry parity for the merge surface. `sd merge <stream>` is fully implemented
// and wired into the CLI, but its registry entry (the source of truth for
// `sd schema`, docs, and generated agent prompts) must include the merge surface
// and the `resolve` `-a` / `-c` flags. These positive assertions pin
// the registry to the actual CLI surface.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { commandSpecs } from "../../src/registry.js";

function spec(path: string) {
  return commandSpecs.find((c) => c.path.length === 1 && c.path[0] === path);
}

function flagNames(path: string): string[] {
  const s = spec(path);
  assert.ok(s, `registry has a '${path}' command`);
  return s!.input.flags.map((f) => f.name);
}

describe("registry / merge surface parity", () => {
  it("catalogs the local stream merge command with its positional and modes", () => {
    const s = spec("merge");
    assert.ok(s, "registry catalogs 'merge' so it appears in sd schema");
    assert.deepEqual(s!.input.positionals.map((arg) => arg.name), ["stream"], "merge takes an optional source stream");
    assert.equal(s!.input.positionals[0]?.required, false, "merge stream positional is optional");
    const flags = s!.input.flags.map((f) => f.name);
    assert.ok(flags.includes("-f"), "merge documents the -f force flag");
    assert.ok(commandSpecs.some((entry) => entry.path.join(" ") === "merge abort"), "registry catalogs merge abort");
    assert.ok(commandSpecs.some((entry) => entry.path.join(" ") === "merge continue"), "registry catalogs merge continue");
  });

  it("catalogs resolve's by-ref and by-chunk acceptance flags", () => {
    const flags = flagNames("resolve");
    assert.ok(flags.includes("-a"), "resolve documents -a <ref>");
    assert.ok(flags.includes("-c"), "resolve documents -c <id>");
  });
});
