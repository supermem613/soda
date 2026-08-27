import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type {
  ManifestOracleContext,
  ManifestOracleHandlersFactory,
} from "./contract-manifest-oracle-types.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, runtimeTypeName } from "../../src/domain/runtime-type.js";

describe("basic-phantom manifest execution wiring", () => {
  it("uses the frozen manifest contract and ordered handler map", async () => {
    const manifest = /* SAFETY: asserted as { contracts: Array<{ id: string; steps: Array<{ id: string }>; }>; }. */ JSON.parse(
      fs.readFileSync(
        path.resolve(process.cwd(), "test/contracts/dsl/manifests/m03-basic-b.manifest.json"),
        "utf8",
      ),
    ) as {
      contracts: Array<{
        id: string;
        steps: Array<{ id: string }>;
      }>;
    };
    const contract = manifest.contracts.find((candidate) => candidate.id === "basic-phantom");
    assert.ok(contract, "m03-basic-b.manifest.json must contain the basic-phantom contract");
    const expectedStepIds = contract.steps.map((step) => step.id);

    const cards = /* SAFETY: asserted as JsonObject. */ (await import("../contracts/git/basic-contract-cards.js")) as JsonObject;

    const handlersMessage =
      "basic-contract-cards.js must export phantomStatusHandlers as a GitManifestHandlersFactory";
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
    const handlersValue = cards.phantomStatusHandlers;
    assert.equal(runtimeTypeName(handlersValue), "function", handlersMessage);
    const handlersFactory = /* SAFETY: asserted as ManifestOracleHandlersFactory. */ handlersValue as ManifestOracleHandlersFactory;
    const handlers = handlersFactory(inertContext, []);
    assert.deepEqual(Object.keys(handlers), expectedStepIds);

    const basicPhantomContract = cards.basicPhantomContract;
    assert.ok(
      isObjectOrNull(basicPhantomContract) &&
        basicPhantomContract !== null &&
        !Array.isArray(basicPhantomContract) &&
        "id" in basicPhantomContract &&
        basicPhantomContract.id === "basic-phantom",
      "basic-contract-cards.js must export basicPhantomContract from the m03-basic-b manifest",
    );
    const wrapperSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-phantom-contract.test.ts"),
      "utf8",
    );
    assert.ok(wrapperSource.includes("runGitManifestContract("));
    assert.equal(wrapperSource.includes("runGitCard("), false);

    const cardsSource = fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/git/basic-contract-cards.ts"),
      "utf8",
    );
    assert.equal(cardsSource.includes("basicPhantomCard"), false);
  });
});
