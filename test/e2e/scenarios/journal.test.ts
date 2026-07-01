import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { buildProgram } from "../../../src/cli-main.js";
import type { SdGlobalOpts } from "../../../src/domain/types.js";

describe("journal CLI surface", () => {
  it("registers the journal command in the main CLI", () => {
    const program = buildProgram({ workingDir: process.cwd() } as SdGlobalOpts);
    const command = program.commands.find((entry) => entry.name() === "journal");
    assert.ok(command);
    assert.match(command?.description() ?? "", /journal operation history/);
  });
});
