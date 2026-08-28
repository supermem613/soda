import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { hasConfiguredOrigin } from "../../src/context.js";
import type { SdContext } from "../../src/context.js";

function ctxWithOriginUrl(originUrl: string | null): SdContext {
  return /* SAFETY: asserted as SdContext. */ { meta: { originUrl } } as SdContext;
}

describe("hasConfiguredOrigin", () => {
  it("treats origin as usable only when the context carries an origin url", () => {
    assert.equal(hasConfiguredOrigin(ctxWithOriginUrl("https://example.com/repo.git"), "origin"), true);
  });

  it("treats origin as not configured when the context origin url is null", () => {
    assert.equal(hasConfiguredOrigin(ctxWithOriginUrl(null), "origin"), false);
  });

  it("treats any non-origin remote as usable regardless of the origin url", () => {
    assert.equal(hasConfiguredOrigin(ctxWithOriginUrl(null), "upstream"), true);
  });
});
