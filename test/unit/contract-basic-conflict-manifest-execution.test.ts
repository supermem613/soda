import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type { ManifestOracleContext, ManifestOracleHandlersFactory } from "./contract-manifest-oracle-types.js";

describe("basic-conflict manifest execution", () => {
  it("uses the manifest contract and handler factory", async () => {
    const manifest = JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), "test/contracts/dsl/manifests/m02-basic-a.manifest.json"),
        "utf8",
      ),
    ) as {
      contracts: Array<{
        id: string;
        steps: Array<{ id: string }>;
      }>;
    };
    const contract = manifest.contracts.find((candidate) => candidate.id === "basic-conflict");
    assert.ok(contract, "m02-basic-a.manifest.json must contain the basic-conflict contract");
    const expectedStepIds = contract.steps.map((step) => step.id);

    const cards = (await import("../contracts/git/basic-contract-cards.js")) as Record<string, unknown>;

    const handlersFactoryValue = cards.samePathConflictContinueHandlers;
    assert.equal(
      typeof handlersFactoryValue,
      "function",
      "basic-contract-cards.js must export samePathConflictContinueHandlers as a GitManifestHandlersFactory",
    );
    const handlersFactory = handlersFactoryValue as ManifestOracleHandlersFactory;

    const inertContext: ManifestOracleContext = {
      repoRoot: "",
      metadata: {
        platform: process.platform,
        gitVersion: "inert",
      },
      writeFile: () => {
        throw new Error("inert context must not be used");
      },
      readFile: () => {
        throw new Error("inert context must not be used");
      },
      runCommand: () => {
        throw new Error("inert context must not be used");
      },
      runUserCommand: () => {
        throw new Error("inert context must not be used");
      },
    };

    const handlers = handlersFactory(inertContext, []);
    assert.deepEqual(Object.keys(handlers), expectedStepIds);

    const basicConflictContract = cards.basicConflictContract;
    assert.ok(
      basicConflictContract !== null &&
        typeof basicConflictContract === "object" &&
        !Array.isArray(basicConflictContract) &&
        "id" in basicConflictContract &&
        basicConflictContract.id === "basic-conflict",
      "basic-contract-cards.js must export basicConflictContract from the m02-basic-a manifest",
    );

    const wrapperSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-conflict-contract.test.ts"),
      "utf8",
    );
    assert.ok(wrapperSource.includes("runGitManifestContract("));
    assert.equal(wrapperSource.includes("runGitCard("), false);

    const cardsSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-contract-cards.ts"),
      "utf8",
    );
    assert.equal(cardsSource.includes("samePathConflictContinueCard"), false);
  });
});
