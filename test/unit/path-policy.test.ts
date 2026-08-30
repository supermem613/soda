import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { commandSpecs } from "../../src/registry.js";
import {
  COMMAND_PATH_POLICIES,
  type CommandPathPolicy,
} from "../../src/commands/pathPolicy.js";

function policyKey(policy: Pick<CommandPathPolicy, "command" | "argument">): string {
  return `${policy.command.join(" ")}:${policy.argument}`;
}

function commandSpec(path: string) {
  const spec = commandSpecs.find((candidate) => candidate.path.join(" ") === path);
  assert.ok(spec, path);
  return spec;
}

describe("path policy inventory", () => {
  it("only declares policies for registered commands and arguments", () => {
    const failures: string[] = [];

    for (const policy of COMMAND_PATH_POLICIES) {
      const spec = commandSpecs.find((candidate) => candidate.path.join(" ") === policy.command.join(" "));
      if (!spec) {
        failures.push(`${policyKey(policy)} is not a registered command`);
        continue;
      }
      const positionalNames = spec.input.positionals.map((arg) => arg.name);
      const args = new Set([
        ...positionalNames,
        ...positionalNames.flatMap((arg) => arg.split("|")),
        ...spec.input.flags.map((flag) => flag.name),
      ]);
      if (!args.has(policy.argument)) {
        failures.push(`${policyKey(policy)} is not a registered argument`);
      }
    }

    assert.deepEqual(failures, []);
  });

  it("keeps registry examples aligned with path selector families", () => {
    const expectedSelectorExamples = new Map([
      ["assign", ["assign -c 1234.5 .", "assign -c 1234.5 src/..."]],
      ["chunks", ["chunks .", "chunks src/..."]],
      ["diff", ["diff .", "diff src/..."]],
      ["rewind", ["rewind -n src/...@HEAD"]],
      ["files", ["files .", "files src/...", "files ...@HEAD~1"]],
      ["print", ["print -q src/..."]],
      ["filelog", ["filelog src/..."]],
    ]);

    for (const [path, examples] of expectedSelectorExamples) {
      const actual = commandSpec(path).examples;
      for (const example of examples) {
        assert.ok(actual.includes(example), `${path} missing registry example: ${example}`);
      }
    }

    for (const policy of COMMAND_PATH_POLICIES.filter((candidate) => candidate.family === "single-repo-file")) {
      const actual = commandSpec(policy.command.join(" ")).examples.join("\n");
      assert.doesNotMatch(actual, /(^|\s)(\.|\.{3}|[^ ]*[*?][^ ]*|[^ ]*\/\.{3})(:|@|\s|$)/, policyKey(policy));
    }
  });
});
