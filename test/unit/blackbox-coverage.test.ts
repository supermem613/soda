import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { commandSpecs } from "../../src/registry.js";
import { CAPTURE_EXEMPT, CAPTURED_SAMPLES } from "../fixtures/blackboxCoverage.js";

const registryCommands = new Set(commandSpecs.filter((command) => command.path.length === 1).map((command) => command.path[0]));

function sorted(values: Iterable<string>): string[] {
  return [...values].sort();
}

describe("blackbox command coverage accounting", () => {
  it("classifies every registry command as captured or exempt", () => {
    const classified = new Set([...CAPTURED_SAMPLES.keys(), ...CAPTURE_EXEMPT.keys()]);
    const unclassified = sorted([...registryCommands].filter((command) => !classified.has(command)));
    const phantom = sorted([...classified].filter((command) => !registryCommands.has(command)));

    assert.deepEqual(
      unclassified,
      [],
      unclassified
        .map(
          (command) =>
            `Command '${command}' is in the registry but not classified for blackbox coverage. Route it through runCommand/runMutatingCommand and add a sample to test/fixtures/blackboxCoverage.ts, or add it to CAPTURE_EXEMPT with a reason.`,
        )
        .join("\n"),
    );
    assert.deepEqual(
      phantom,
      [],
      `Blackbox coverage classifies command(s) that are not in the registry: ${phantom.join(", ")}`,
    );
  });

  it("does not classify any command as both captured and exempt", () => {
    const overlap = sorted([...CAPTURED_SAMPLES.keys()].filter((command) => CAPTURE_EXEMPT.has(command)));
    assert.deepEqual(overlap, [], `Command(s) cannot be both captured and exempt: ${overlap.join(", ")}`);
  });
});
