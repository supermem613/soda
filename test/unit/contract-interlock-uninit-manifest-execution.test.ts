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
  "product",
  "asserted",
] as const;

const expectedHandlerKeys = [...expectedStepIds];
const expectedEvidence = [
  'ctx.runCommand(["init"])',
  'ctx.writeFile("README.md", "base\\n")',
  'ctx.runCommand(["config", "--local", "user.name", "Contract Card"])',
  'ctx.runCommand(["config", "--local", "user.email", "contract@example.com"])',
  'ctx.runCommand(["add", "README.md"])',
  'ctx.runCommand(["commit", "-m", "initial"])',
  "await initializeOrAdopt(ctx.repoRoot);",
  'ctx.writeFile("tracked.txt", "changed\\n")',
  'ctx.runCommand(["add", "tracked.txt"])',
  "assert.equal(blocked.status, 1",
  "uninstallGitInterlock(ctx.repoRoot);",
  "assert.equal(result.commands[1].status, 0",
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
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "initializeOrAdopt("],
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
  "uninit-remove-interlock": "uninstallGitInterlock(",
  "uninit-successful-raw-commit": "ctx.runUserCommand(",
};

type InterlockManifestContracts = {
  rawCommitContract: ContractManifestContract;
  uninitContract: ContractManifestContract;
};

function sourceRegion(source: string, handlerKey: string): string {
  const marker = `  "${handlerKey}":`;
  const start = source.indexOf(marker);
  assert.notEqual(start, -1, `handler source for ${handlerKey} should exist`);
  const end = source.indexOf("\n  },", start + marker.length);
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
    sourceLines[step.source.line - 1]?.trim(),
    step.source.evidence,
    `step ${step.id} source line should point to its exact live evidence`,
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
        index < 11
          ? "test/contracts/git/interlock-contract-cards.ts"
          : "test/contracts/git/interlock-uninit-contract.test.ts",
        `step ${step.id} should name its true provenance file`,
      );
      assertSourceEvidenceMatchesLiveLine(step);
      assert.match(
        step.source.evidence,
        new RegExp(expectedEvidence[index].replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
        `step ${step.id} should preserve source evidence`,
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

    for (const sourcePath of testTypeScriptSources()) {
      const source = fs.readFileSync(sourcePath, "utf8");
      assert.equal(source.includes(legacyRunnerName), false, `${sourcePath} must not consume the legacy runner`);
      assert.equal(source.includes(legacyDefinitionName), false, `${sourcePath} must not consume the legacy card definition`);
    }
  });
});
