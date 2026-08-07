import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
  type ContractManifestStep,
} from "../contracts/dsl/manifest.js";
import type {
  GitCardRunContext,
  GitManifestHandlersFactory,
} from "../contracts/git/harness.js";

const fixtureId = "raw-user-git-commit-is-unblocked-after-uninit";
const expectedStepIds = [
  "uninit-harness-init",
  "uninit-write-readme",
  "uninit-config-user-name",
  "uninit-config-user-email",
  "uninit-add-readme",
  "uninit-initial-commit",
  "uninit-install-interlock",
  "uninit-write-tracked",
  "uninit-add-tracked",
  "uninit-blocked-raw-commit",
  "uninit-output-interlock",
  "uninit-output-guidance",
  "uninit-remove-interlock",
  "uninit-successful-raw-commit",
] as const;

const expectedCategories = [
  "setup",
  "setup",
  "setup",
  "setup",
  "setup",
  "setup",
  "product",
  "setup",
  "setup",
  "asserted",
  "asserted",
  "asserted",
  "product",
  "asserted",
] as const;

const expectedHandlerKeys = [...expectedStepIds];
const transferredHandlerAssertions = [
  'assert.match(blockedOutput, /raw git commit blocked/i, "the blocked commit should mention the raw commit interlock");',
  'assert.match(blockedOutput, /sd submit/i, "the blocked commit should point users to sd submit");',
] as const;
const transferredFacets = [
  "output:raw git commit blocked",
  "output:sd submit",
] as const;
const transferredObligations = [
  "raw-user-git-commit-exits-1",
  "raw-user-git-commit-reports-interlock",
  "raw-user-git-commit-reports-sd-guidance",
] as const;
const expectedBlockedRawCommitFacets = [
  "before-uninit",
  "exit-status:1",
  "user-git",
] as const;
const expectedBlockedRawCommitObligations = [
  "raw-user-git-commit-blocks-before-uninit",
  "raw-user-git-commit-exits-1",
] as const;
const expectedEvidence = [
  "      const init = ctx.runCommand([\"init\"]);",
  "      ctx.writeFile(\"README.md\", \"base\\n\");",
  "      const userName = ctx.runCommand([\"config\", \"--local\", \"user.name\", \"Contract Card\"]);",
  "      const userEmail = ctx.runCommand([\"config\", \"--local\", \"user.email\", \"contract@example.com\"]);",
  "      const staged = ctx.runCommand([\"add\", \"README.md\"]);",
  "      const initial = ctx.runCommand([\"commit\", \"-m\", \"initial\"]);",
  "      await initializeOrAdopt(ctx.repoRoot);",
  "      ctx.writeFile(\"tracked.txt\", \"changed\\n\");",
  "      const staged = ctx.runCommand([\"add\", \"tracked.txt\"]);",
  "      assert.equal(blocked.status, 1, \"the initial raw git commit should be blocked before uninit\");",
  "      assert.match(blockedOutput, /raw git commit blocked/i, \"the blocked commit should mention the raw commit interlock\");",
  "      assert.match(blockedOutput, /sd submit/i, \"the blocked commit should point users to sd submit\");",
  "      uninstallGitInterlock(ctx.repoRoot);",
  "    assert.equal(result.commands[1].status, 0, \"the raw commit after uninit should succeed\");",
] as const;

type SourceRule = {
  required: string;
  forbidden: readonly string[];
};

const handlerSourceRules: Readonly<Record<(typeof expectedStepIds)[number], SourceRule>> = {
  "uninit-harness-init": {
    required: 'ctx.runCommand(["init"])',
    forbidden: ["ctx.writeFile(", '["config"', '["add"', '["commit"', "ctx.runUserCommand(", "initializeOrAdopt("],
  },
  "uninit-write-readme": {
    required: 'ctx.writeFile("README.md", "base\\n")',
    forbidden: ["ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt("],
  },
  "uninit-config-user-name": {
    required: 'ctx.runCommand(["config", "--local", "user.name", "Contract Card"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["add"', '["commit"', "initializeOrAdopt("],
  },
  "uninit-config-user-email": {
    required: 'ctx.runCommand(["config", "--local", "user.email", "contract@example.com"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["add"', '["commit"', "initializeOrAdopt("],
  },
  "uninit-add-readme": {
    required: 'ctx.runCommand(["add", "README.md"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["config"', '["commit"', "initializeOrAdopt("],
  },
  "uninit-initial-commit": {
    required: 'ctx.runCommand(["commit", "-m", "initial"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["config"', '["add"', "initializeOrAdopt("],
  },
  "uninit-install-interlock": {
    required: "await initializeOrAdopt(ctx.repoRoot);",
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "ctx.runUserCommand("],
  },
  "uninit-write-tracked": {
    required: 'ctx.writeFile("tracked.txt", "changed\\n")',
    forbidden: ["ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt("],
  },
  "uninit-add-tracked": {
    required: 'ctx.runCommand(["add", "tracked.txt"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["config"', '["commit"', "initializeOrAdopt("],
  },
  "uninit-blocked-raw-commit": {
    required: 'ctx.runUserCommand(["commit", "-m", "raw commit"])',
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "initializeOrAdopt(", "assert.match("],
  },
  "uninit-output-interlock": {
    required: "raw git commit blocked",
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt(", "commands.push("],
  },
  "uninit-output-guidance": {
    required: "sd submit",
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt(", "commands.push("],
  },
  "uninit-remove-interlock": {
    required: "uninstallGitInterlock(ctx.repoRoot);",
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt("],
  },
  "uninit-successful-raw-commit": {
    required: 'ctx.runUserCommand(["commit", "-m", "raw commit after uninit"])',
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "initializeOrAdopt("],
  },
};

const actionTokens: Readonly<Record<(typeof expectedStepIds)[number], string>> = {
  "uninit-harness-init": "ctx.runCommand(",
  "uninit-write-readme": "ctx.writeFile(",
  "uninit-config-user-name": "ctx.runCommand(",
  "uninit-config-user-email": "ctx.runCommand(",
  "uninit-add-readme": "ctx.runCommand(",
  "uninit-initial-commit": "ctx.runCommand(",
  "uninit-install-interlock": "initializeOrAdopt(",
  "uninit-write-tracked": "ctx.writeFile(",
  "uninit-add-tracked": "ctx.runCommand(",
  "uninit-blocked-raw-commit": "ctx.runUserCommand(",
  "uninit-output-interlock": "assert.match(",
  "uninit-output-guidance": "assert.match(",
  "uninit-remove-interlock": "uninstallGitInterlock(",
  "uninit-successful-raw-commit": "ctx.runUserCommand(",
};

type InterlockManifestContracts = {
  rawCommitContract: ContractManifestContract;
  uninitContract: ContractManifestContract;
};

function sourceRegion(source: string, handlerKey: string): string {
  const marker = `"${handlerKey}":`;
  const start = source.indexOf(marker);
  assert.notEqual(start, -1, `handler source for ${handlerKey} should exist`);
  const end = source.indexOf("\n    },", start + marker.length);
  assert.notEqual(end, -1, `handler source for ${handlerKey} should have a boundary`);
  return source.slice(start, end);
}

function readContractManifests(): InterlockManifestContracts {
  const manifest = validateContractManifest(
    JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), "test/contracts/dsl/manifests/m07-interlock-b.manifest.json"),
        "utf8",
      ),
    ) as ContractManifest,
  );
  const rawCommitContract = manifest.contracts.find((candidate) => candidate.id === "interlock-raw-commit");
  const uninitContract = manifest.contracts.find((candidate) => candidate.id === "interlock-uninit");
  assert.ok(rawCommitContract, "manifest contract interlock-raw-commit should exist");
  assert.ok(uninitContract, "manifest contract interlock-uninit should exist");
  return { rawCommitContract, uninitContract };
}

function assertSourceEvidenceMatchesLiveLine(step: ContractManifestStep): void {
  const sourceLines = fs.readFileSync(path.resolve(process.cwd(), step.source.file), "utf8").split(/\r?\n/);
  assert.equal(
    sourceLines[step.source.line - 1],
    step.source.evidence,
    `step ${step.id} source line should equal its exact live evidence`,
  );
}

function sourceLinesFor(contract: ContractManifestContract, file: string): number[] {
  return contract.steps
    .filter((step) => step.source.file === file)
    .map((step) => step.source.line);
}

function assertUninitSourceAnchorsStayAboveRawCommit(
  uninitContract: ContractManifestContract,
  rawCommitContract: ContractManifestContract,
): void {
  const sourceFile = "test/contracts/git/interlock-contract-cards.ts";
  const uninitSourceLines = sourceLinesFor(uninitContract, sourceFile);
  const rawCommitSourceLines = sourceLinesFor(rawCommitContract, sourceFile);
  assert.ok(uninitSourceLines.length > 0, "the uninit contract should anchor live card evidence");
  assert.ok(rawCommitSourceLines.length > 0, "the raw commit contract should anchor live card evidence");
  assert.ok(
    Math.max(...uninitSourceLines) < Math.min(...rawCommitSourceLines),
    "uninit source anchors should stay above raw commit source anchors",
  );
}

function assertBlockedStepOwnsTransferredContract(contract: ContractManifestContract): void {
  const blockedStep = contract.steps.find((step) => step.id === "uninit-blocked-raw-commit");
  assert.ok(blockedStep, "the blocked raw commit step should exist");
  assert.deepEqual(
    blockedStep.facets,
    expectedBlockedRawCommitFacets,
    "the blocked step should own the code-unit-sorted status facet union",
  );
  assert.deepEqual(
    blockedStep.obligations,
    expectedBlockedRawCommitObligations,
    "the blocked step should own the code-unit-sorted status obligation union",
  );
  const outputInterlockStep = contract.steps.find((step) => step.id === "uninit-output-interlock");
  const outputGuidanceStep = contract.steps.find((step) => step.id === "uninit-output-guidance");
  assert.ok(outputInterlockStep, "the output interlock step should exist");
  assert.ok(outputGuidanceStep, "the output guidance step should exist");
  assert.deepEqual(outputInterlockStep.facets, [transferredFacets[0]]);
  assert.deepEqual(outputInterlockStep.obligations, [transferredObligations[1]]);
  assert.deepEqual(outputGuidanceStep.facets, [transferredFacets[1]]);
  assert.deepEqual(outputGuidanceStep.obligations, [transferredObligations[2]]);
  assertOnlyOwnerWithinUninit(contract, "facets", transferredFacets[0], "uninit-output-interlock");
  assertOnlyOwnerWithinUninit(contract, "facets", transferredFacets[1], "uninit-output-guidance");
  assertOnlyOwnerWithinUninit(
    contract,
    "obligations",
    transferredObligations[0],
    "uninit-blocked-raw-commit",
  );
  assertOnlyOwnerWithinUninit(
    contract,
    "obligations",
    transferredObligations[1],
    "uninit-output-interlock",
  );
  assertOnlyOwnerWithinUninit(
    contract,
    "obligations",
    transferredObligations[2],
    "uninit-output-guidance",
  );
}

function assertOnlyOwnerWithinUninit(
  contract: ContractManifestContract,
  field: "facets" | "obligations",
  value: string,
  ownerId: string,
): void {
  assert.deepEqual(
    contract.steps.filter((step) => step[field].includes(value)).map((step) => step.id),
    [ownerId],
    `${value} should have exactly one owner within the interlock-uninit contract`,
  );
}

function testTypeScriptSources(): string[] {
  return fs
    .readdirSync(path.resolve(process.cwd(), "test"), { recursive: true })
    .filter((entry): entry is string =>
      typeof entry === "string" &&
      entry.endsWith(".ts") &&
      !entry.startsWith("unit/") &&
      !entry.startsWith("unit\\"),
    )
    .map((entry) => path.resolve(process.cwd(), "test", entry));
}

describe("uninit manifest wiring oracle", () => {
  it("requires the explicit ordered action map and isolated handlers", async () => {
    const { rawCommitContract, uninitContract: contract } = readContractManifests();
    assertUninitSourceAnchorsStayAboveRawCommit(contract, rawCommitContract);
    assertBlockedStepOwnsTransferredContract(contract);
    assert.deepEqual(
      contract.steps.map((step) => step.id),
      expectedStepIds,
      "uninit manifest order should expose every legacy action",
    );
    assert.deepEqual(
      contract.steps.map((step) => step.category),
      expectedCategories,
      "uninit manifest categories should remain truthful",
    );
    contract.steps.forEach((step, index) => {
      assert.equal(step.fixtureId, fixtureId, `step ${step.id} should retain the legacy fixture id`);
      assert.deepEqual(
        step.dependsOn,
        index === 0 ? [] : [expectedStepIds[index - 1]],
        `step ${step.id} should depend on the preceding action`,
      );
      assert.equal(
        step.source.file,
        index < 13
          ? "test/contracts/git/interlock-contract-cards.ts"
          : "test/contracts/git/interlock-uninit-contract.test.ts",
        `step ${step.id} should name its true provenance file`,
      );
      assertSourceEvidenceMatchesLiveLine(step);
      assert.equal(
        step.source.evidence,
        expectedEvidence[index],
        `step ${step.id} should preserve exact source evidence`,
      );
    });

    const modulePath = "../contracts/git/interlock-contract-cards.js";
    const cards = await import(modulePath) as typeof import("../contracts/git/interlock-contract-cards.js") & {
      uninitContract?: ContractManifestContract;
      uninitHandlers?: GitManifestHandlersFactory;
    };
    assert.ok(cards.uninitContract, "the uninit contract should be exported");
    assert.ok(cards.uninitHandlers, "the uninit handler factory should be exported");

    const handlers = cards.uninitHandlers({} as GitCardRunContext, []);
    assert.deepEqual(
      Object.keys(handlers),
      expectedHandlerKeys,
      "handler keys should exactly follow manifest order",
    );

    const cardsSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/interlock-contract-cards.ts"),
      "utf8",
    );
    const wrapperSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/interlock-uninit-contract.test.ts"),
      "utf8",
    );
    const legacyCardName = ["rawUserGitCommit", "UnblockedAfterUninitCard"].join("");
    const legacyRunnerName = ["runGit", "Card"].join("");
    const legacyDefinitionName = ["GitCard", "Definition"].join("");
    assert.doesNotMatch(cardsSource, new RegExp(`\\b${legacyCardName}\\b`), "the coarse uninit card should be absent");
    assert.match(wrapperSource, /runGitManifestContract/, "the wrapper should run the manifest contract");
    assert.doesNotMatch(wrapperSource, new RegExp(`\\b${legacyRunnerName}\\b`), "the wrapper should not run the legacy runner");

    const baseline = JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), "test/contracts/dsl/baselines/interlock-uninit.json"),
        "utf8",
      ),
    ) as { spawnCounts?: { parent?: unknown; descendant?: unknown } };
    assert.equal(baseline.spawnCounts?.parent, 12, "the immutable baseline must preserve twelve parent git spawns");
    assert.equal(baseline.spawnCounts?.descendant, 0, "the immutable baseline must preserve zero descendants");

    expectedHandlerKeys.forEach((handlerKey) => {
      const region = sourceRegion(cardsSource, handlerKey);
      const rule = handlerSourceRules[handlerKey];
      assert.match(
        region,
        new RegExp(rule.required.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
        `${handlerKey} should contain only its named imperative action`,
      );
      for (const forbidden of rule.forbidden) {
        assert.equal(region.includes(forbidden), false, `${handlerKey} should not contain ${forbidden}`);
      }
      const actionToken = actionTokens[handlerKey];
      assert.equal(
        region.split(actionToken).length - 1,
        1,
        `${handlerKey} should contain exactly one named imperative action`,
      );
    });

    const outputInterlockRegion = sourceRegion(cardsSource, "uninit-output-interlock");
    const outputGuidanceRegion = sourceRegion(cardsSource, "uninit-output-guidance");
    assert.equal(
      outputInterlockRegion.includes(transferredHandlerAssertions[0]),
      true,
      "the uninit output interlock handler should own the transferred interlock assertion",
    );
    assert.equal(
      outputGuidanceRegion.includes(transferredHandlerAssertions[1]),
      true,
      "the uninit output guidance handler should own the transferred guidance assertion",
    );

    for (const sourcePath of testTypeScriptSources()) {
      const source = fs.readFileSync(sourcePath, "utf8");
      assert.equal(source.includes(legacyRunnerName), false, `${sourcePath} must not consume the legacy runner`);
      assert.equal(source.includes(legacyDefinitionName), false, `${sourcePath} must not consume the legacy card definition`);
    }
  });
});
