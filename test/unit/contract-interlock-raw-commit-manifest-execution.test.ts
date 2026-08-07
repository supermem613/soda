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

const fixtureId = "raw-user-git-commit-is-blocked-after-sd-init";
const expectedStepIds = [
  "raw-commit-harness-init",
  "raw-commit-write-readme",
  "raw-commit-config-user-name",
  "raw-commit-config-user-email",
  "raw-commit-add-readme",
  "raw-commit-initial-commit",
  "raw-commit-install-interlock",
  "raw-commit-write-tracked",
  "raw-commit-add-tracked",
  "raw-commit-user-git-status",
  "raw-commit-output-interlock",
  "raw-commit-output-guidance",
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
] as const;

const expectedHandlerKeys = [...expectedStepIds];

const expectedEvidence = [
  '    const init = ctx.runCommand(["init"]);',
  '    ctx.writeFile("README.md", "base\\n");',
  '    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);',
  '    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);',
  '    const staged = ctx.runCommand(["add", "README.md"]);',
  '    const initial = ctx.runCommand(["commit", "-m", "initial"]);',
  "    await initializeOrAdopt(ctx.repoRoot);",
  '    ctx.writeFile("tracked.txt", "changed\\n");',
  '    const staged = ctx.runCommand(["add", "tracked.txt"]);',
  '    assert.equal(commitCommand.status, 1, "the blocked commit should fail");',
  '    assert.match(output, /raw git commit blocked/i, "the blocked commit should mention the raw commit interlock");',
  '    assert.match(output, /sd submit/i, "the blocked commit should point users to sd submit");',
] as const;

type SourceRule = {
  required: string;
  forbidden: readonly string[];
};

const handlerSourceRules: Readonly<Record<(typeof expectedStepIds)[number], SourceRule>> = {
  "raw-commit-harness-init": {
    required: 'ctx.runCommand(["init"])',
    forbidden: ["ctx.writeFile(", '["config"', '["add"', '["commit"', "ctx.runUserCommand(", "initializeOrAdopt("],
  },
  "raw-commit-write-readme": {
    required: 'ctx.writeFile("README.md", "base\\n")',
    forbidden: ["ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt("],
  },
  "raw-commit-config-user-name": {
    required: 'ctx.runCommand(["config", "--local", "user.name", "Contract Card"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["add"', '["commit"', "initializeOrAdopt("],
  },
  "raw-commit-config-user-email": {
    required: 'ctx.runCommand(["config", "--local", "user.email", "contract@example.com"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["add"', '["commit"', "initializeOrAdopt("],
  },
  "raw-commit-add-readme": {
    required: 'ctx.runCommand(["add", "README.md"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["config"', '["commit"', "initializeOrAdopt("],
  },
  "raw-commit-initial-commit": {
    required: 'ctx.runCommand(["commit", "-m", "initial"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["config"', '["add"', "initializeOrAdopt("],
  },
  "raw-commit-install-interlock": {
    required: "await initializeOrAdopt(ctx.repoRoot);",
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "ctx.runUserCommand("],
  },
  "raw-commit-write-tracked": {
    required: 'ctx.writeFile("tracked.txt", "changed\\n")',
    forbidden: ["ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt("],
  },
  "raw-commit-add-tracked": {
    required: 'ctx.runCommand(["add", "tracked.txt"])',
    forbidden: ["ctx.writeFile(", "ctx.runUserCommand(", '["config"', '["commit"', "initializeOrAdopt("],
  },
  "raw-commit-user-git-status": {
    required: 'ctx.runUserCommand(["commit", "-m", "raw commit"])',
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "initializeOrAdopt("],
  },
  "raw-commit-output-interlock": {
    required: "raw git commit blocked",
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt(", "commands.push("],
  },
  "raw-commit-output-guidance": {
    required: "sd submit",
    forbidden: ["ctx.writeFile(", "ctx.runCommand(", "ctx.runUserCommand(", "initializeOrAdopt(", "commands.push("],
  },
};

const actionTokens: Readonly<Record<(typeof expectedStepIds)[number], string>> = {
  "raw-commit-harness-init": "ctx.runCommand(",
  "raw-commit-write-readme": "ctx.writeFile(",
  "raw-commit-config-user-name": "ctx.runCommand(",
  "raw-commit-config-user-email": "ctx.runCommand(",
  "raw-commit-add-readme": "ctx.runCommand(",
  "raw-commit-initial-commit": "ctx.runCommand(",
  "raw-commit-install-interlock": "initializeOrAdopt(",
  "raw-commit-write-tracked": "ctx.writeFile(",
  "raw-commit-add-tracked": "ctx.runCommand(",
  "raw-commit-user-git-status": "ctx.runUserCommand(",
  "raw-commit-output-interlock": "assert.match(",
  "raw-commit-output-guidance": "assert.match(",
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

describe("raw commit manifest wiring oracle", () => {
  it("requires the explicit ordered action map and isolated handlers", async () => {
    const { rawCommitContract: contract, uninitContract } = readContractManifests();
    assertUninitSourceAnchorsStayAboveRawCommit(uninitContract, contract);
    assert.deepEqual(
      contract.steps.map((step) => step.id),
      expectedStepIds,
      "raw commit manifest order should expose every legacy action",
    );
    assert.deepEqual(
      contract.steps.map((step) => step.category),
      expectedCategories,
      "raw commit manifest categories should remain truthful",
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
        index < 9
          ? "test/contracts/git/interlock-contract-cards.ts"
          : "test/contracts/git/interlock-raw-commit-contract.test.ts",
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
      rawUserGitCommitHandlers?: GitManifestHandlersFactory;
      rawUserGitCommitContract?: ContractManifestContract;
    };
    assert.ok(cards.rawUserGitCommitContract, "the raw commit contract should be exported");
    assert.ok(cards.rawUserGitCommitHandlers, "the raw commit handler factory should be exported");

    const handlers = cards.rawUserGitCommitHandlers({} as GitCardRunContext, []);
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
      path.resolve(process.cwd(), "test/contracts/git/interlock-raw-commit-contract.test.ts"),
      "utf8",
    );
    assert.doesNotMatch(
      cardsSource,
      /\brawUserGitCommitBlockedCard\b/,
      "the coarse raw commit card should be absent",
    );
    assert.match(wrapperSource, /\brunGitManifestContract\b/, "the wrapper should run the manifest contract");
    assert.doesNotMatch(wrapperSource, /\brunGitCard\b/, "the wrapper should not run a git card");

    const baseline = JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), "test/contracts/dsl/baselines/interlock-raw-commit.json"),
        "utf8",
      ),
    ) as { spawnCounts?: { parent?: unknown } };
    assert.equal(typeof baseline.spawnCounts?.parent, "number");
    assert.ok(
      (baseline.spawnCounts?.parent as number) > 0,
      "the captured baseline must prove positive parent git spawning",
    );

    expectedHandlerKeys.forEach((handlerKey) => {
      const region = sourceRegion(cardsSource, handlerKey);
      const rule = handlerSourceRules[handlerKey];
      assert.match(
        region,
        new RegExp(rule.required.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")),
        `${handlerKey} should contain only its named imperative action`,
      );
      for (const forbidden of rule.forbidden) {
        assert.equal(
          region.includes(forbidden),
          false,
          `${handlerKey} should not contain ${forbidden}`,
        );
      }
      const actionToken = actionTokens[handlerKey];
      assert.equal(
        region.split(actionToken).length - 1,
        1,
        `${handlerKey} should contain exactly one named imperative action`,
      );
    });
  });
});
