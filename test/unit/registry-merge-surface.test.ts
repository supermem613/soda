// Registry parity for the merge surface. `sd merge <stream>` is fully implemented
// and wired into the CLI, but its registry entry (the source of truth for
// `sd schema`, docs, and generated agent prompts) was never added when Phase 2
// landed, and `resolve` gained `--accept` / `--chunk` without its entry being
// updated. These positive assertions pin the registry to the actual CLI surface
// so `sd schema` lists the merge command and the by-ref / by-chunk resolve flags.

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
    assert.deepEqual(s!.input.positionals.map((arg) => arg.name), ["stream"], "merge takes the source stream positional");
    assert.equal(s!.input.positionals[0]?.required, false, "merge stream positional is optional");
    const flags = s!.input.flags.map((f) => f.name);
    assert.ok(flags.includes("-f"), "merge documents the -f force flag");
    assert.ok(flags.includes("--abort"), "merge documents --abort");
    assert.ok(flags.includes("--continue"), "merge documents --continue");
  });

  it("catalogs resolve's by-ref and by-chunk acceptance flags", () => {
    const flags = flagNames("resolve");
    assert.ok(flags.includes("--accept"), "resolve documents --accept <ref>");
    assert.ok(flags.includes("--chunk"), "resolve documents --chunk <id>");
  });
});
