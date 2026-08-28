import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import type {
  ManifestOracleContext,
  ManifestOracleHandlersFactory,
} from "./contract-manifest-oracle-types.js";
import * as basicCards from "../contracts/git/basic-contract-cards.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

type BasicManifestCase = {
  id: string;
  contractExport: keyof typeof basicCards;
  handlersExport: keyof typeof basicCards;
  deletedWrapper: string;
};

// One table replaces seven near-identical MOVE-all wiring files.
const CASES: BasicManifestCase[] = [
  {
    id: "basic-blame",
    contractExport: "basicBlameContract",
    handlersExport: "blameContentsHandlers",
    deletedWrapper: "test/contracts/git/basic-blame-contract.test.ts",
  },
  {
    id: "basic-conflict",
    contractExport: "basicConflictContract",
    handlersExport: "samePathConflictContinueHandlers",
    deletedWrapper: "test/contracts/git/basic-conflict-contract.test.ts",
  },
  {
    id: "basic-exec-bit",
    contractExport: "basicExecBitContract",
    handlersExport: "execBitHandlers",
    deletedWrapper: "test/contracts/git/basic-exec-bit-contract.test.ts",
  },
  {
    id: "basic-merge-revert",
    contractExport: "basicMergeRevertContract",
    handlersExport: "mergeCommitRevertHandlers",
    deletedWrapper: "test/contracts/git/basic-merge-revert-contract.test.ts",
  },
  {
    id: "basic-side-effect",
    contractExport: "basicSideEffectContract",
    handlersExport: "basicSideEffectHandlers",
    deletedWrapper: "test/contracts/git/basic-side-effect-contract.test.ts",
  },
  {
    id: "basic-staged-diff",
    contractExport: "basicStagedDiffContract",
    handlersExport: "stagedDiffNamesHandlers",
    deletedWrapper: "test/contracts/git/basic-staged-diff-contract.test.ts",
  },
  {
    id: "basic-status-tracked-file",
    contractExport: "basicStatusTrackedFileContract",
    handlersExport: "statusAndDiffHandlers",
    deletedWrapper: "test/contracts/git/basic-status-contract.test.ts",
  },
];

function inertContext(): ManifestOracleContext {
  return {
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
}

describe("basic manifest execution wiring", () => {
  for (const c of CASES) {
    it(`keeps ${c.id} handlers ordered and deletes the PAL wrapper`, async () => {
      const cards: typeof basicCards = basicCards;
      const contractValue = cards[c.contractExport];
      const contract = /* SAFETY: asserted as { id?: string; steps?: Array<{ id: string }> }. */ contractValue as { id?: string; steps?: Array<{ id: string }> };
      assert.equal(contract?.id, c.id);
      const expectedStepIds = (contract.steps ?? []).map((step) => step.id);
      assert.ok(expectedStepIds.length > 0);

      const handlersValue = cards[c.handlersExport];
      assert.equal(runtimeTypeName(handlersValue), "function");
      const handlers = (/* SAFETY: asserted as ManifestOracleHandlersFactory. */ handlersValue as ManifestOracleHandlersFactory)(inertContext(), []);
      assert.deepEqual(Object.keys(handlers), expectedStepIds);

      assert.equal(
        fs.existsSync(path.resolve(process.cwd(), c.deletedWrapper)),
        false,
        "production contract wrapper must stay deleted after MOVE-all",
      );
    });
  }
});
