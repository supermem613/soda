import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type {
  ManifestOracleContext,
  ManifestOracleHandlersFactory,
} from "./contract-manifest-oracle-types.js";

describe("basic-exec-bit manifest execution wiring", () => {
  it("uses the frozen manifest contract and ordered handler map", async () => {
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
    const contract = manifest.contracts.find((candidate) => candidate.id === "basic-exec-bit");
    assert.ok(contract, "m02-basic-a.manifest.json must contain the basic-exec-bit contract");
    const expectedStepIds = contract.steps.map((step) => step.id);

    const cards = (await import("../contracts/git/basic-contract-cards.js")) as Record<string, unknown>;

    const handlersMessage =
      "basic-contract-cards.js must export execBitHandlers as a GitManifestHandlersFactory";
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
    const handlersValue = cards.execBitHandlers;
    assert.equal(typeof handlersValue, "function", handlersMessage);
    const handlersFactory = handlersValue as ManifestOracleHandlersFactory;
    const handlers = handlersFactory(inertContext, []);
    assert.deepEqual(Object.keys(handlers), expectedStepIds);

    const basicExecBitContract = cards.basicExecBitContract;
    assert.ok(
      typeof basicExecBitContract === "object" &&
        basicExecBitContract !== null &&
        !Array.isArray(basicExecBitContract) &&
        "id" in basicExecBitContract &&
        basicExecBitContract.id === "basic-exec-bit",
      "basic-contract-cards.js must export basicExecBitContract from the m02-basic-a manifest",
    );

    const wrapperSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-exec-bit-contract.test.ts"),
      "utf8",
    );
    assert.ok(wrapperSource.includes("runGitManifestContract("));
    assert.equal(wrapperSource.includes("runGitCard("), false);

    const cardsSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-contract-cards.ts"),
      "utf8",
    );
    assert.equal(cardsSource.includes("execBitCard"), false);
  });
});
