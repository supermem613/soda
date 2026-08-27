import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type {
  ManifestOracleContext,
  ManifestOracleHandlersFactory,
} from "./contract-manifest-oracle-types.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

type ManifestStep = {
  id: string;
};

type ManifestContract = {
  id: string;
  steps: ManifestStep[];
};

type ManifestRecord = {
  contracts: ManifestContract[];
};

type SpawnCountBaseline = {
  spawnCounts: {
    parent: number;
  };
};

function isRecord<TUnparsed>(value: TUnparsed): value is JsonObject {
  return isObjectOrNull(value) && value !== null;
}

function isManifestRecord<TUnparsed>(value: TUnparsed): value is ManifestRecord {
  if (!isRecord(value) || !Array.isArray(value.contracts)) {
    return false;
  }
  return value.contracts.every((candidate) => {
    if (
      !isRecord(candidate) ||
      !isRuntimeString(candidate.id) ||
      !Array.isArray(candidate.steps)
    ) {
      return false;
    }
    return candidate.steps.every(
      (step) => isRecord(step) && isRuntimeString(step.id),
    );
  });
}

function isSpawnCountBaseline<TUnparsed>(value: TUnparsed): value is SpawnCountBaseline {
  if (!isRecord(value) || !isRecord(value.spawnCounts)) {
    return false;
  }
  return (
    isRuntimeNumber(value.spawnCounts.parent) &&
    Number.isInteger(value.spawnCounts.parent) &&
    value.spawnCounts.parent >= 0
  );
}

describe("coexistence manifest execution wiring", () => {
  it("uses the frozen manifest contract and ordered handler map", async () => {
    const manifestValue: unknown = JSON.parse(
      fs.readFileSync(
        path.resolve(
          process.cwd(),
          "test/contracts/dsl/manifests/m06-interlock-a.manifest.json",
        ),
        "utf8",
      ),
    );
    assert.ok(
      isManifestRecord(manifestValue),
      "m06-interlock-a.manifest.json must contain typed contract definitions",
    );
    const contract = manifestValue.contracts.find(
      (candidate) => candidate.id === "interlock-coexistence-prior-hook",
    );
    assert.ok(
      contract,
      "m06-interlock-a.manifest.json must contain the interlock-coexistence-prior-hook contract",
    );
    const expectedStepIds = contract.steps.map((step) => step.id);

    const cardsValue: unknown = await import(
      "../contracts/git/interlock-contract-cards.js"
    );
    assert.ok(
      isRecord(cardsValue),
      "interlock-contract-cards.js must export a module namespace",
    );
    const cards: JsonObject = cardsValue;

    const contractValue = cards.coexistencePriorHookContract;
    assert.ok(
      isRecord(contractValue) &&
        contractValue.id === "interlock-coexistence-prior-hook",
      "interlock-contract-cards.js must export coexistencePriorHookContract from the m06-interlock-a manifest",
    );

    const handlersMessage =
      "interlock-contract-cards.js must export coexistencePriorHookHandlers as a GitManifestHandlersFactory";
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
    const handlersValue = cards.coexistencePriorHookHandlers;
    assert.equal(runtimeTypeName(handlersValue), "function", handlersMessage);
    const handlersFactory = /* SAFETY: asserted as ManifestOracleHandlersFactory. */ handlersValue as ManifestOracleHandlersFactory;
    const handlers = handlersFactory(inertContext, []);
    assert.deepEqual(Object.keys(handlers), expectedStepIds);

    const cardsSource = fs.readFileSync(
      path.resolve(
        process.cwd(),
        "test/contracts/git/interlock-contract-cards.ts",
      ),
      "utf8",
    );
    assert.equal(cardsSource.includes("coexistencePriorHookCard"), false);
    const handlersExportStart = cardsSource.indexOf(
      "export const coexistencePriorHookHandlers:",
    );
    const nextExportStart = cardsSource.indexOf(
      "\nexport const ",
      handlersExportStart + 1,
    );
    const handlersExportEnd =
      nextExportStart >= 0 ? nextExportStart : cardsSource.length;
    assert.ok(
      handlersExportStart >= 0 && handlersExportEnd > handlersExportStart,
      "interlock-contract-cards.ts must contain an isolatable coexistencePriorHookHandlers export region",
    );
    const handlersSource = cardsSource.slice(
      handlersExportStart,
      handlersExportEnd,
    );
    const directSpawnCalls =
      handlersSource.match(/ctx\.run(?:User)?Command\(/g)?.length ?? 0;
    const installCalls =
      handlersSource.match(/installGitInterlock\(/g)?.length ?? 0;
    const observedSpawnCount = directSpawnCalls + installCalls * 2;

    const baselineValue: unknown = JSON.parse(
      fs.readFileSync(
        path.resolve(
          process.cwd(),
          "test/contracts/dsl/baselines/interlock-coexistence.json",
        ),
        "utf8",
      ),
    );
    assert.ok(
      isSpawnCountBaseline(baselineValue),
      "interlock-coexistence.json must contain an integer spawnCounts.parent baseline",
    );
    assert.equal(
      observedSpawnCount,
      baselineValue.spawnCounts.parent,
      "coexistence handler spawn count must match the frozen baseline",
    );

    const wrapperSource = fs.readFileSync(
      path.resolve(
        process.cwd(),
        "test/contracts/git/interlock-coexistence-contract.test.ts",
      ),
      "utf8",
    );
    assert.ok(wrapperSource.includes("runGitManifestContract("));
    assert.equal(wrapperSource.includes("runGitCard("), false);
  });
});
