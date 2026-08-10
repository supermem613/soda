import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type {
  ManifestOracleContext,
  ManifestOracleHandlersFactory,
} from "./contract-manifest-oracle-types.js";

describe("basic-merge-revert manifest execution wiring", () => {
  it("keeps handlers ordered to the relocated contract and deletes the PAL wrapper", async () => {
    const cards = (await import("../contracts/git/basic-contract-cards.js")) as Record<string, unknown>;
    const contract = cards.basicMergeRevertContract as { id?: string; steps?: Array<{ id: string }> };
    assert.equal(contract?.id, "basic-merge-revert");
    const expectedStepIds = (contract.steps ?? []).map((step) => step.id);
    assert.ok(expectedStepIds.length > 0);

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
    const handlersValue = cards.mergeCommitRevertHandlers;
    assert.equal(typeof handlersValue, "function");
    const handlers = (handlersValue as ManifestOracleHandlersFactory)(inertContext, []);
    assert.deepEqual(Object.keys(handlers), expectedStepIds);

    assert.equal(
      fs.existsSync(path.resolve(process.cwd(), "test/contracts/git/basic-merge-revert-contract.test.ts")),
      false,
      "production contract wrapper must stay deleted after MOVE-all",
    );
  });
});
