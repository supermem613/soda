import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type {
  ManifestOracleContext,
  ManifestOracleHandlersFactory,
} from "./contract-manifest-oracle-types.js";

type ManifestStep = {
  id: string;
};

type ManifestContract = {
  id: string;
  steps: ManifestStep[];
};

type ManifestShape = {
  contracts: ManifestContract[];
};

type SpawnCountBaseline = {
  spawnCounts: {
    parent: number;
  };
};

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function isManifestShape(value: unknown): value is ManifestShape {
  if (!isRecord(value) || !Array.isArray(value.contracts)) {
    return false;
  }
  return value.contracts.every((candidate) => {
    if (
      !isRecord(candidate) ||
      typeof candidate.id !== "string" ||
      !Array.isArray(candidate.steps)
    ) {
      return false;
    }
    return candidate.steps.every(
      (step) => isRecord(step) && typeof step.id === "string",
    );
  });
}

function isSpawnCountBaseline(value: unknown): value is SpawnCountBaseline {
  if (!isRecord(value) || !isRecord(value.spawnCounts)) {
    return false;
  }
  return (
    typeof value.spawnCounts.parent === "number" &&
    Number.isInteger(value.spawnCounts.parent) &&
    value.spawnCounts.parent >= 0
  );
}

describe("basic-staged-diff manifest execution wiring", () => {
  it("uses the frozen manifest contract and ordered handler map", async () => {
    const manifestValue: unknown = JSON.parse(
      fs.readFileSync(
        path.resolve(
          process.cwd(),
          "test/contracts/dsl/manifests/m03-basic-b.manifest.json",
        ),
        "utf8",
      ),
    );
    assert.ok(
      isManifestShape(manifestValue),
      "m03-basic-b.manifest.json must contain typed contract definitions",
    );
    const contract = manifestValue.contracts.find(
      (candidate) => candidate.id === "basic-staged-diff",
    );
    assert.ok(
      contract,
      "m03-basic-b.manifest.json must contain the basic-staged-diff contract",
    );
    const expectedStepIds = contract.steps.map((step) => step.id);

    const cardsValue: unknown = await import(
      "../contracts/git/basic-contract-cards.js"
    );
    assert.ok(
      isRecord(cardsValue),
      "basic-contract-cards.js must export a module namespace",
    );
    const cards = cardsValue;

    const handlersMessage =
      "basic-contract-cards.js must export stagedDiffNamesHandlers as a GitManifestHandlersFactory";
    const inertContext: ManifestOracleContext = {
      repoRoot: "",
      metadata: {
        platform: process.platform,
        gitVersion: "",
      },
      writeFile() {
        throw new Error("inert context writeFile was invoked");
      },
      readFile() {
        throw new Error("inert context readFile was invoked");
      },
      runCommand() {
        throw new Error("inert context runCommand was invoked");
      },
      runUserCommand() {
        throw new Error("inert context runUserCommand was invoked");
      },
    };
    const handlersValue = cards.stagedDiffNamesHandlers;
    assert.equal(typeof handlersValue, "function", handlersMessage);
    const handlersFactory = handlersValue as ManifestOracleHandlersFactory;
    const handlers = handlersFactory(inertContext, []);
    assert.deepEqual(Object.keys(handlers), expectedStepIds);

    const cardsSource = fs.readFileSync(
      path.resolve(
        process.cwd(),
        "test/contracts/git/basic-contract-cards.ts",
      ),
      "utf8",
    );
    const handlersExportStart = cardsSource.indexOf(
      "export const stagedDiffNamesHandlers:",
    );
    const nextExportStart = cardsSource.indexOf(
      "\nexport const ",
      handlersExportStart + 1,
    );
    const handlersExportEnd =
      nextExportStart >= 0 ? nextExportStart : cardsSource.length;
    assert.ok(
      handlersExportStart >= 0 && handlersExportEnd > handlersExportStart,
      "basic-contract-cards.ts must contain an isolatable stagedDiffNamesHandlers export region",
    );
    const handlersSource = cardsSource.slice(
      handlersExportStart,
      handlersExportEnd,
    );
    const observedSpawnCount =
      handlersSource.split("ctx.runCommand(").length - 1;

    const baselineValue: unknown = JSON.parse(
      fs.readFileSync(
        path.resolve(
          process.cwd(),
          "test/contracts/dsl/baselines/basic-staged-diff.json",
        ),
        "utf8",
      ),
    );
    assert.ok(
      isSpawnCountBaseline(baselineValue),
      "basic-staged-diff.json must contain an integer spawnCounts.parent baseline",
    );
    assert.equal(
      observedSpawnCount,
      baselineValue.spawnCounts.parent,
      "staged-diff handler spawn count must match the frozen baseline",
    );

    const basicStagedDiffContract = cards.basicStagedDiffContract;
    assert.ok(
      isRecord(basicStagedDiffContract) &&
        !Array.isArray(basicStagedDiffContract) &&
        "id" in basicStagedDiffContract &&
        basicStagedDiffContract.id === "basic-staged-diff",
      "basic-contract-cards.js must export basicStagedDiffContract from the m03-basic-b manifest",
    );

    const wrapperSource = fs.readFileSync(
      path.resolve(
        process.cwd(),
        "test/contracts/git/basic-staged-diff-contract.test.ts",
      ),
      "utf8",
    );
    assert.ok(wrapperSource.includes("runGitManifestContract("));
    assert.equal(wrapperSource.includes("runGitCard("), false);
    assert.equal(cardsSource.includes("stagedDiffNamesCard"), false);
  });
});
