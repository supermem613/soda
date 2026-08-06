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
  it("recognizes, round-trips, and unsets sidequest.enabled", () => {
    assert.equal(isConfigKey("sidequest.enabled"), true);

    const config = setConfigValue(emptyConfig(), "sidequest.enabled", "false");
    const unsetEnabled = unsetConfigValue(config, "sidequest.enabled");

    assert.equal(configValue(config, "sidequest.enabled"), "false");
    assert.equal(configValue(unsetEnabled, "sidequest.enabled"), undefined);
    assert.equal(unsetEnabled.sidequest, undefined);
  });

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

  it("recognizes and round-trips sidequest.sparse", () => {
    const sparseKey = "sidequest.sparse";
    assert.equal(isConfigKey(sparseKey), true);
    if (!isConfigKey(sparseKey)) {
      assert.fail("sidequest.sparse should be a known config key");
    }

    const config = setConfigValue(emptyConfig(), sparseKey, "src,docs");
    const unsetSparse = unsetConfigValue(config, sparseKey);

    assert.equal(configValue(config, sparseKey), "src,docs");
    assert.equal(configValue(unsetSparse, sparseKey), undefined);
    assert.equal(unsetSparse.sidequest, undefined);
  });

  it("removes sidequest.setup and prunes empty sidequest objects", () => {
    const withSetup = setConfigValue(emptyConfig(), "sidequest.setup", "install");
    const unsetSetup = unsetConfigValue(withSetup, "sidequest.setup");

    assert.equal(configValue(unsetSetup, "sidequest.setup"), undefined);
    assert.equal(unsetSetup.sidequest, undefined);
  });

  it("recognizes and round-trips sidequest.finishCheck", () => {
    assert.equal(isConfigKey("sidequest.finishCheck"), true);

    const config = setConfigValue(emptyConfig(), "sidequest.finishCheck", "auto");

    assert.equal(configValue(config, "sidequest.finishCheck"), "auto");
  });

  it("round-trips sidequest.finishCheck with an explicit command", () => {
    const config = setConfigValue(emptyConfig(), "sidequest.finishCheck", "npm test");

    assert.equal(configValue(config, "sidequest.finishCheck"), "npm test");
  });

  it("removes sidequest.finishCheck and prunes empty sidequest objects", () => {
    const withFinishCheck = setConfigValue(emptyConfig(), "sidequest.finishCheck", "auto");
    const unsetFinishCheck = unsetConfigValue(withFinishCheck, "sidequest.finishCheck");

    assert.equal(configValue(unsetFinishCheck, "sidequest.finishCheck"), undefined);
    assert.equal(unsetFinishCheck.sidequest, undefined);
  });

  it("parses sidequest.finishCheck values", () => {
    const parsed = parseConfigFile({ version: 1, sidequest: { finishCheck: "auto" } }, "config.json");

    assert.deepEqual(parsed.sidequest, { finishCheck: "auto" });
  });

  it("parses sidequest.setup values and rejects unknown sidequest keys", () => {
    const parsed = parseConfigFile({ version: 1, sidequest: { setup: "install" } }, "config.json");

    assert.deepEqual(parsed.sidequest, { setup: "install" });
    assert.throws(
      () => parseConfigFile({ version: 1, sidequest: { extra: "123" } }, "config.json"),
      /unknown sidequest key "extra"/,
    );
  });

  it("parses sidequest.sparse values", () => {
    const parsed = parseConfigFile({ version: 1, sidequest: { sparse: "src,docs" } }, "config.json");

    assert.deepEqual(parsed.sidequest, { sparse: "src,docs" });
  });

  it("parses profile repoDefaults for allowed sidequest defaults", () => {
    const parsed = parseConfigFile(
      {
        version: 1,
        repoDefaults: [
          {
            match: "github.com/supermem613/soda",
            values: {
              "sidequest.root": "C:\\s",
              "sidequest.setup": "off",
              "sidequest.sparse": "src,docs",
            },
          },
        ],
      },
      "config.json",
    );

    assert.deepEqual(parsed.repoDefaults, [
      {
        match: "github.com/supermem613/soda",
        values: {
          "sidequest.root": "C:\\s",
          "sidequest.setup": "off",
          "sidequest.sparse": "src,docs",
        },
      },
    ]);
  });

  it("rejects invalid repoDefaults entries", () => {
    assert.throws(
      () => parseConfigFile({ version: 1, repoDefaults: [{ match: "", values: { "sidequest.root": "C:\\s" } }] }, "config.json"),
      /field "repoDefaults\[0\]\.match" must not be empty/,
    );
    assert.throws(
      () => parseConfigFile({ version: 1, repoDefaults: [{ match: "github.com/*", values: {} }] }, "config.json"),
      /field "repoDefaults\[0\]\.values" must not be empty/,
    );
    assert.throws(
      () =>
        parseConfigFile(
          { version: 1, repoDefaults: [{ match: "github.com/*", values: { "sidequest.finishCheck": "npm test" } }] },
          "config.json",
        ),
      /repoDefaults\[0\]\.values cannot set "sidequest.finishCheck"/,
    );
    assert.throws(
      () =>
        parseConfigFile(
          { version: 1, repoDefaults: [{ match: "github.com/*", values: { "user.name": "Marcus" } }] },
          "config.json",
        ),
      /repoDefaults\[0\]\.values cannot set "user.name"/,
    );
  });
});
