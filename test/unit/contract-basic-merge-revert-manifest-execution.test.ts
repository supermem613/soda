import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type {
  ManifestOracleContext,
  ManifestOracleHandlersFactory,
} from "./contract-manifest-oracle-types.js";

describe("basic-merge-revert manifest execution", () => {
  it("uses the manifest contract and ordered handler map", async () => {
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
    const contract = manifest.contracts.find((candidate) => candidate.id === "basic-merge-revert");
    assert.ok(contract, "m02-basic-a.manifest.json must contain the basic-merge-revert contract");
    const expectedStepIds = contract.steps.map((step) => step.id);

    const cards = (await import("../contracts/git/basic-contract-cards.js")) as Record<string, unknown>;

    const handlersFactoryValue = cards.mergeCommitRevertHandlers;
    const handlersMessage =
      "basic-contract-cards.js must export mergeCommitRevertHandlers as a GitManifestHandlersFactory";
    assert.equal(
      typeof handlersFactoryValue,
      "function",
      handlersMessage,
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

    const basicMergeRevertContract = cards.basicMergeRevertContract;
    assert.ok(
      basicMergeRevertContract !== null &&
        typeof basicMergeRevertContract === "object" &&
        !Array.isArray(basicMergeRevertContract) &&
        "id" in basicMergeRevertContract &&
        basicMergeRevertContract.id === "basic-merge-revert",
      "basic-contract-cards.js must export basicMergeRevertContract from the m02-basic-a manifest",
    );

    const wrapperSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-merge-revert-contract.test.ts"),
      "utf8",
    );
    assert.ok(wrapperSource.includes("runGitManifestContract("));
    assert.equal(wrapperSource.includes("runGitCard("), false);

    const cardsSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-contract-cards.ts"),
      "utf8",
    );
    assert.equal(cardsSource.includes("mergeCommitRevertCard"), false);
  });
});
