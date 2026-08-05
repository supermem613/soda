import { describe, it } from "node:test";
import assert from "node:assert/strict";
import type { SdContext } from "../../src/context.js";
import { createVdiffProviderOperations } from "../../src/vdiff/providerOperations.js";
import { createVdiffProviders } from "../../src/review/providers.js";

const providerKeys = ["getBundle", "getManifest", "getFile", "getBlame", "getSources", "getSource"];

function providerOptions(committedPreviewMode: boolean, ellipsisAlias: boolean) {
  return {
    ctx: {} as SdContext,
    activeDiffOptions: {},
    committedPreviewMode,
    ellipsisAlias,
    historyDepth: 1,
    operations: createVdiffProviderOperations(),
  };
}

describe("vdiff provider factory", () => {
  it("returns the six-key renderer-neutral provider contract", () => {
    const committedProviders = createVdiffProviders(providerOptions(true, false));

    assert.deepEqual(Object.keys(committedProviders), providerKeys);
    assert.equal(typeof committedProviders.getBundle, "function");
    assert.equal(typeof committedProviders.getManifest, "function");
    assert.equal(committedProviders.getFile, undefined);
    assert.equal(committedProviders.getBlame, undefined);
    assert.equal(committedProviders.getSources, undefined);
    assert.equal(committedProviders.getSource, undefined);

    const liveProviders = createVdiffProviders(providerOptions(false, false));
    assert.equal(typeof liveProviders.getFile, "function");
    assert.equal(typeof liveProviders.getBlame, "function");

    const historyProviders = createVdiffProviders(providerOptions(false, true));
    assert.equal(typeof historyProviders.getSources, "function");
    assert.equal(typeof historyProviders.getSource, "function");

    assert.doesNotThrow(() => {
      createVdiffProviders(providerOptions(false, true));
    });
  });
});
