import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import {
  configValue,
  emptyConfig,
  isConfigKey,
  parseConfigFile,
  setConfigValue,
  unsetConfigValue,
} from "../../../src/config/schema.js";

describe("sidequest setup config schema", () => {
  it("recognizes and round-trips sidequest.setup", () => {
    assert.equal(isConfigKey("sidequest.setup"), true);

    const config = setConfigValue(emptyConfig(), "sidequest.setup", "off");

    assert.equal(configValue(config, "sidequest.setup"), "off");
  });

  it("keeps sidequest.root and sidequest.setup independent", () => {
    const withRoot = setConfigValue(emptyConfig(), "sidequest.root", "/tmp/root");
    const withBoth = setConfigValue(withRoot, "sidequest.setup", "install");

    assert.equal(configValue(withBoth, "sidequest.root"), "/tmp/root");
    assert.equal(configValue(withBoth, "sidequest.setup"), "install");
  });

  it("removes sidequest.setup and prunes empty sidequest objects", () => {
    const withSetup = setConfigValue(emptyConfig(), "sidequest.setup", "install");
    const unsetSetup = unsetConfigValue(withSetup, "sidequest.setup");

    assert.equal(configValue(unsetSetup, "sidequest.setup"), undefined);
    assert.equal(unsetSetup.sidequest, undefined);
  });

  it("parses sidequest.setup values and rejects unknown sidequest keys", () => {
    const parsed = parseConfigFile({ version: 1, sidequest: { setup: "install" } }, "config.json");

    assert.deepEqual(parsed.sidequest, { setup: "install" });
    assert.throws(
      () => parseConfigFile({ version: 1, sidequest: { extra: "123" } }, "config.json"),
      /unknown sidequest key "extra"/,
    );
  });
});
