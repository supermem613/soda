import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../contracts/dsl/manifest.js";
import type { JsonObject } from "../../src/domain/json.js";

// Local stubs only — unit tests must not import the contract harness module.
interface GitCardRunContext {}
type GitManifestHandlersFactory = (
  ctx: GitCardRunContext,
  commands: unknown[],
) => JsonObject;

type StepExpectation = {
  id: string;
  category: string;
  fixtureId: string;
  dependsOn: string[];
  facets: string[];
  obligations: string[];
  source: {
    file: string;
    line: number;
    evidence: string;
  };
};

const expectedSteps = [
  {
    "id": "uninit-harness-init",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [],
    "facets": [],
    "obligations": [
      "raw-commit-repository-initialized",
      "uninit-repository-initialized"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 144,
      "evidence": "      materializePlainSeed(ctx.repoRoot);"
    }
  },
  {
    "id": "uninit-write-readme",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-harness-init"
    ],
    "facets": [],
    "obligations": [
      "raw-commit-initial-file-created",
      "uninit-initial-file-created"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 147,
      "evidence": "      // seed"
    }
  },
  {
    "id": "uninit-config-user-name",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-write-readme"
    ],
    "facets": [],
    "obligations": [
      "raw-commit-user-name-configured",
      "uninit-user-name-configured"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 150,
      "evidence": "      // seed"
    }
  },
  {
    "id": "uninit-config-user-email",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-config-user-name"
    ],
    "facets": [],
    "obligations": [
      "raw-commit-user-email-configured",
      "uninit-user-email-configured"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 153,
      "evidence": "      // seed"
    }
  },
  {
    "id": "uninit-add-readme",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-config-user-email"
    ],
    "facets": [],
    "obligations": [
      "raw-commit-initial-file-staged",
      "uninit-initial-file-staged"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 156,
      "evidence": "      // seed"
    }
  },
  {
    "id": "uninit-initial-commit",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-add-readme"
    ],
    "facets": [],
    "obligations": [
      "raw-commit-initial-commit-created",
      "uninit-initial-commit-created"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 159,
      "evidence": "      // seed"
    }
  },
  {
    "id": "uninit-install-interlock",
    "category": "product",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-initial-commit"
    ],
    "facets": [
      "interlock-installed"
    ],
    "obligations": [
      "raw-commit-interlock-installed",
      "uninit-interlock-installed"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 162,
      "evidence": "      await initializeOrAdopt(ctx.repoRoot);"
    }
  },
  {
    "id": "uninit-write-tracked",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-install-interlock"
    ],
    "facets": [],
    "obligations": [
      "raw-commit-tracked-file-created",
      "uninit-tracked-file-created"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 165,
      "evidence": "      ctx.writeFile(\"tracked.txt\", \"changed\\n\");"
    }
  },
  {
    "id": "uninit-add-tracked",
    "category": "setup",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-write-tracked"
    ],
    "facets": [],
    "obligations": [
      "raw-commit-tracked-file-staged",
      "uninit-tracked-file-staged"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 168,
      "evidence": "      stageRootWorktreeFileViaFs(ctx.repoRoot, \"tracked.txt\");"
    }
  },
  {
    "id": "uninit-blocked-raw-commit",
    "category": "asserted",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-add-tracked"
    ],
    "facets": [
      "before-uninit",
      "exit-status:1",
      "user-git"
    ],
    "obligations": [
      "raw-user-git-commit-blocks-before-uninit",
      "raw-user-git-commit-exits-1"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 171,
      "evidence": "      const blocked = ctx.runUserCommand([\"commit\", \"-m\", \"raw commit\"]);"
    }
  },
  {
    "id": "uninit-output-interlock",
    "category": "asserted",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-blocked-raw-commit"
    ],
    "facets": [
      "output:raw git commit blocked"
    ],
    "obligations": [
      "raw-user-git-commit-reports-interlock"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 177,
      "evidence": "      assert.match(blockedOutput, /raw git commit blocked/i, \"the blocked commit should mention the raw commit interlock\");"
    }
  },
  {
    "id": "uninit-output-guidance",
    "category": "asserted",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-output-interlock"
    ],
    "facets": [
      "output:sd submit"
    ],
    "obligations": [
      "raw-user-git-commit-reports-sd-guidance"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 180,
      "evidence": "      assert.match(blockedOutput, /sd submit/i, \"the blocked commit should point users to sd submit\");"
    }
  },
  {
    "id": "uninit-remove-interlock",
    "category": "product",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-output-guidance"
    ],
    "facets": [
      "interlock-uninstalled"
    ],
    "obligations": [
      "uninit-interlock-removed"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 183,
      "evidence": "      uninstallGitInterlock(ctx.repoRoot);"
    }
  },
  {
    "id": "uninit-successful-raw-commit",
    "category": "asserted",
    "fixtureId": "raw-user-git-commit-is-unblocked-after-uninit",
    "dependsOn": [
      "uninit-remove-interlock"
    ],
    "facets": [
      "user-git",
      "exit-status:0",
      "after-uninit"
    ],
    "obligations": [
      "raw-user-git-commit-exits-0-after-uninit"
    ],
    "source": {
      "file": "test/contracts/git/interlock-contract-cards.ts",
      "line": 186,
      "evidence": "      const successful = ctx.runUserCommand([\"commit\", \"-m\", \"raw commit after uninit\"]);"
    }
  }
] satisfies StepExpectation[];
const expectedStepIds = expectedSteps.map((step) => step.id);

function readUninitContract(): ContractManifestContract {
  const manifest = validateContractManifest(
    /* SAFETY: asserted as ContractManifest. */ JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), "test/contracts/dsl/manifests/m07-interlock-b.manifest.json"),
        "utf8",
      ),
    ) as ContractManifest,
  );
  const uninitContract = manifest.contracts.find((candidate) => candidate.id === "interlock-uninit");
  assert.ok(uninitContract, "manifest contract interlock-uninit should exist");
  return uninitContract;
}

function assertSourceEvidenceMatchesLiveLine(step: StepExpectation): void {
  const sourceLines = fs.readFileSync(path.resolve(process.cwd(), step.source.file), "utf8").split(/\r?\n/);
  assert.equal(
    sourceLines[step.source.line - 1],
    step.source.evidence,
    `step ${step.id} source line should equal its exact live evidence`,
  );
}

function handlerRegion(source: string, id: string): string {
  const start = source.indexOf(`    "${id}":`);
  assert.ok(start >= 0, `handler ${id} should exist in the uninit factory`);
  const next = source.indexOf("\n    \"", start + 1);
  const factoryEnd = source.indexOf("\n  };\n};", start + 1);
  assert.ok(factoryEnd >= 0, "uninit handler factory should have a terminator");
  return source.slice(start, next < 0 ? factoryEnd : next);
}

describe("uninit manifest wiring oracle", () => {
  it("requires the exact coalesced manifest contract and ordered handler map", async () => {
    const contract = readUninitContract();
    assert.deepEqual(
      contract.steps.map((step) => step.id),
      expectedStepIds,
      "uninit manifest order should expose every retained action",
    );

    contract.steps.forEach((step, index) => {
      const expected = expectedSteps[index];
      assert.equal(step.id, expected.id);
      assert.equal(step.category, expected.category, `step ${step.id} should retain its category`);
      assert.equal(step.fixtureId, expected.fixtureId, `step ${step.id} should retain its fixture id`);
      assert.deepEqual(step.dependsOn, expected.dependsOn, `step ${step.id} should preserve the mapped dependency union`);
      assert.deepEqual(step.facets, expected.facets, `step ${step.id} should preserve the code-unit-sorted facet union`);
      assert.deepEqual(step.obligations, expected.obligations, `step ${step.id} should preserve the code-unit-sorted obligation union`);
      assert.deepEqual(step.source, expected.source, `step ${step.id} should preserve exact source provenance`);
      assertSourceEvidenceMatchesLiveLine(expected);
    });

    const cards = /* SAFETY: asserted as typeof import("../contracts/git/interlock-contract-cards.js") & { uninitContract?: ContractManifestContract; uninitHandlers?: GitManifestHandlersFactory; }. */ await import("../contracts/git/interlock-contract-cards.js") as typeof import("../contracts/git/interlock-contract-cards.js") & {
      uninitContract?: ContractManifestContract;
      uninitHandlers?: GitManifestHandlersFactory;
    };
    assert.ok(cards.uninitContract, "the uninit contract should be exported");
    assert.ok(cards.uninitHandlers, "the uninit handler factory should be exported");
    assert.deepEqual(
      cards.uninitContract.steps.map((step) => step.id),
      expectedStepIds,
      "the exported uninit contract should come from the m07 manifest",
    );

    const handlers = cards.uninitHandlers(/* SAFETY: asserted as GitCardRunContext. */ {} as GitCardRunContext, []);
    assert.deepEqual(
      Object.keys(handlers),
      expectedStepIds,
      "handler keys should exactly follow manifest order",
    );
    const cardsSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/interlock-contract-cards.ts"),
      "utf8",
    );
    const actionTokenByStep = new Map<string, string | null>([
      ["uninit-harness-init", "materializePlainSeed("],
      ["uninit-write-readme", null],
      ["uninit-config-user-name", null],
      ["uninit-config-user-email", null],
      ["uninit-add-readme", null],
      ["uninit-initial-commit", null],
      ["uninit-install-interlock", "initializeOrAdopt("],
      ["uninit-write-tracked", "ctx.writeFile("],
      ["uninit-add-tracked", "stageRootWorktreeFileViaFs("],
      ["uninit-blocked-raw-commit", "ctx.runUserCommand("],
      ["uninit-output-interlock", "assert.match("],
      ["uninit-output-guidance", "assert.match("],
      ["uninit-remove-interlock", "uninstallGitInterlock("],
      ["uninit-successful-raw-commit", "ctx.runUserCommand("],
    ]);
    const actionTokens = [
      "materializePlainSeed(",
      "stageRootWorktreeFileViaFs(",
      "ctx.runCommand(",
      "ctx.runUserCommand(",
      "ctx.writeFile(",
      "initializeOrAdopt(",
      "uninstallGitInterlock(",
      "assert.match(",
    ];
    for (const step of expectedSteps) {
      const region = handlerRegion(cardsSource, step.id);
      if (
        step.source.file ===
        "test/contracts/git/interlock-contract-cards.ts"
      ) {
        assert.ok(
          region.includes(step.source.evidence.trim()),
          `handler ${step.id} should own its declared source evidence`,
        );
      }
      const expectedAction = actionTokenByStep.get(step.id);
      assert.ok(
        actionTokenByStep.has(step.id),
        `handler ${step.id} should declare an action policy`,
      );
      for (const token of actionTokens) {
        const want = expectedAction === null ? 0 : token === expectedAction ? 1 : 0;
        assert.equal(
          region.split(token).length - 1,
          want,
          `handler ${step.id} should contain ${want === 1 ? "exactly one" : "no"} ${token}`,
        );
      }
    }
    for (const id of ["uninit-output-interlock", "uninit-output-guidance"]) {
      const region = handlerRegion(cardsSource, id);
      for (const forbidden of [
        "ctx.runCommand(",
        "ctx.runUserCommand(",
        "ctx.writeFile(",
        "ctx.readFile(",
        "initializeOrAdopt(",
        "commands.push(",
      ]) {
        assert.equal(
          region.includes(forbidden),
          false,
          `${id} should not contain ${forbidden}`,
        );
      }
    }

    const wrapperSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/interlock-uninit-contract.test.ts"),
      "utf8",
    );
    assert.ok(wrapperSource.includes("runGitManifestContract("), "the wrapper should run the manifest contract");

    const baseline = /* SAFETY: asserted as { spawnCounts?: { parent?: unknown; descendant?: unknown } }. */ JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), "test/contracts/dsl/baselines/interlock-uninit.json"),
        "utf8",
      ),
    ) as { spawnCounts?: { parent?: unknown; descendant?: unknown } };
    assert.equal(baseline.spawnCounts?.parent, 5, "the immutable baseline must preserve five parent git spawns");
    assert.equal(baseline.spawnCounts?.descendant, 0, "the immutable baseline must preserve zero descendants");
  });
});
