import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { commandSpecs } from "../../src/registry.js";
import {
  COMMAND_PATH_POLICIES,
  PATH_POLICY_FAMILIES,
  type CommandPathPolicy,
  type PathPolicyFamily,
} from "../../src/commands/pathPolicy.js";

const expectedFamilyMeanings: Record<PathPolicyFamily, { dotMeaning: string; ellipsisMeaning: string; bareDirectoryMeaning: string }> = {
  "opened-file-set": {
    dotMeaning: "opened files under the invocation working directory",
    ellipsisMeaning: "opened files recursively under the invocation working directory",
    bareDirectoryMeaning: "rejected: a bare directory is not a selector, use dir/... to select the opened files under it",
  },
  "tracked-file-set": {
    dotMeaning: "tracked files under the invocation working directory",
    ellipsisMeaning: "tracked files recursively under the invocation working directory",
    bareDirectoryMeaning: "rejected: a bare directory is not a selector, use dir/... to select the tracked files under it",
  },
  "single-repo-file": {
    dotMeaning: "invalid because the command requires one concrete repo file",
    ellipsisMeaning: "invalid because the command requires one concrete repo file",
    bareDirectoryMeaning: "invalid because the command requires one concrete repo file",
  },
  "filesystem-artifact": {
    dotMeaning: "literal filesystem path resolved from the invocation working directory",
    ellipsisMeaning: "literal filesystem path segment, not a recursive selector",
    bareDirectoryMeaning: "literal path segment, not a directory selector",
  },
  "repo-worktree-path": {
    dotMeaning: "the invocation working directory",
    ellipsisMeaning: "literal filesystem path segment, not a recursive selector",
    bareDirectoryMeaning: "literal path segment, not a directory selector",
  },
  "stream-name-alias": {
    dotMeaning: "the current stream",
    ellipsisMeaning: "literal stream name",
    bareDirectoryMeaning: "literal value, not a directory selector",
  },
  identifier: {
    dotMeaning: "literal identifier",
    ellipsisMeaning: "literal identifier",
    bareDirectoryMeaning: "literal value, not a directory selector",
  },
  "shelf-id": {
    dotMeaning: "literal shelf id",
    ellipsisMeaning: "literal shelf id",
    bareDirectoryMeaning: "literal value, not a directory selector",
  },
};

const expectedPolicies: CommandPathPolicy[] = [
  { command: ["schema"], argument: "path", family: "identifier" },
  { command: ["revert"], argument: "file", family: "opened-file-set" },
  { command: ["revert"], argument: "change", family: "identifier" },
  { command: ["assign"], argument: "files", family: "opened-file-set" },
  { command: ["chunk"], argument: "spec", family: "single-repo-file" },
  { command: ["chunks"], argument: "file", family: "opened-file-set" },
  { command: ["resolve"], argument: "file", family: "single-repo-file" },
  { command: ["merge"], argument: "stream", family: "stream-name-alias" },
  { command: ["stream"], argument: "name", family: "identifier" },
  { command: ["diff"], argument: "files", family: "opened-file-set" },
  { command: ["diff"], argument: "--stream", family: "stream-name-alias" },
  { command: ["vdiff"], argument: "--stream", family: "stream-name-alias" },
  { command: ["vdiff"], argument: "--from-diff", family: "filesystem-artifact" },
  { command: ["vdiff"], argument: "--bundle", family: "filesystem-artifact" },
  { command: ["vdiff"], argument: "--html", family: "filesystem-artifact" },
  { command: ["reword"], argument: "commit-ish", family: "identifier" },
  { command: ["reword"], argument: "-c", family: "identifier" },
  { command: ["reword"], argument: "--change", family: "identifier" },
  { command: ["journal"], argument: "eventId", family: "identifier" },
  { command: ["journal"], argument: "--output", family: "filesystem-artifact" },
  { command: ["journal"], argument: "--from", family: "filesystem-artifact" },
  { command: ["init"], argument: "path", family: "repo-worktree-path" },
  { command: ["connect"], argument: "remote", family: "repo-worktree-path" },
  { command: ["connect"], argument: "path", family: "repo-worktree-path" },
  { command: ["clone"], argument: "remote", family: "repo-worktree-path" },
  { command: ["clone"], argument: "path", family: "repo-worktree-path" },
  { command: ["rewind"], argument: "path@rev", family: "tracked-file-set" },
  { command: ["change"], argument: "cl", family: "identifier" },
  { command: ["change"], argument: "-d", family: "identifier" },
  { command: ["change"], argument: "--block-submit", family: "identifier" },
  { command: ["change"], argument: "--allow-submit", family: "identifier" },
  { command: ["files"], argument: "patterns", family: "tracked-file-set" },
  { command: ["print"], argument: "files", family: "tracked-file-set" },
  { command: ["materialize"], argument: "path", family: "single-repo-file" },
  { command: ["materialize"], argument: "-c", family: "identifier" },
  { command: ["describe"], argument: "cls", family: "identifier" },
  { command: ["filelog"], argument: "files", family: "tracked-file-set" },
  { command: ["pack"], argument: "change", family: "identifier" },
  { command: ["pack"], argument: "-o", family: "filesystem-artifact" },
  { command: ["pack"], argument: "--from-diff", family: "filesystem-artifact" },
  { command: ["apply"], argument: "file", family: "filesystem-artifact" },
  { command: ["apply"], argument: "-c", family: "identifier" },
  { command: ["recovery"], argument: "op", family: "identifier" },
  { command: ["recovery"], argument: "-o", family: "filesystem-artifact" },
  { command: ["recovery"], argument: "--output", family: "filesystem-artifact" },
  { command: ["recovery"], argument: "--from", family: "filesystem-artifact" },
  { command: ["sidequest"], argument: "op", family: "identifier" },
  { command: ["sidequest"], argument: "name", family: "identifier" },
  { command: ["sidequest"], argument: "--root", family: "repo-worktree-path" },
  { command: ["sidequest"], argument: "--owner", family: "identifier" },
  { command: ["sidequest"], argument: "--to", family: "identifier" },
  { command: ["shelf", "save"], argument: "cl", family: "identifier" },
  { command: ["shelf", "show"], argument: "id", family: "shelf-id" },
  { command: ["shelf", "restore"], argument: "id", family: "shelf-id" },
  { command: ["shelf", "restore"], argument: "-c", family: "identifier" },
  { command: ["shelf", "delete"], argument: "id", family: "shelf-id" },
];

function policyKey(policy: Pick<CommandPathPolicy, "command" | "argument">): string {
  return `${policy.command.join(" ")}:${policy.argument}`;
}

function commandSpec(path: string) {
  const spec = commandSpecs.find((candidate) => candidate.path.join(" ") === path);
  assert.ok(spec, path);
  return spec;
}

describe("path policy inventory", () => {
  it("declares the eight prepared path policy families and selector meanings", () => {
    assert.deepEqual(Object.keys(PATH_POLICY_FAMILIES).sort(), Object.keys(expectedFamilyMeanings).sort());
    for (const [family, expected] of Object.entries(expectedFamilyMeanings) as Array<[PathPolicyFamily, { dotMeaning: string; ellipsisMeaning: string; bareDirectoryMeaning: string }]>) {
      assert.equal(PATH_POLICY_FAMILIES[family].dotMeaning, expected.dotMeaning);
      assert.equal(PATH_POLICY_FAMILIES[family].ellipsisMeaning, expected.ellipsisMeaning);
      assert.equal(PATH_POLICY_FAMILIES[family].bareDirectoryMeaning, expected.bareDirectoryMeaning);
    }
  });

  it("assigns every prepared path-taking command argument to exactly one family", () => {
    const actual = new Map(COMMAND_PATH_POLICIES.map((policy) => [policyKey(policy), policy.family]));
    const expected = new Map(expectedPolicies.map((policy) => [policyKey(policy), policy.family]));

    assert.deepEqual([...actual.keys()].sort(), [...expected.keys()].sort());
    for (const [key, family] of expected) {
      assert.equal(actual.get(key), family, key);
    }
  });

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
