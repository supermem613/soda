import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import {
  CONFIG_KEYS,
  type ConfigKey,
  configValue,
  emptyConfig,
  parseConfigFile,
  setConfigValue,
  unsetConfigValue,
} from "../../../src/config/schema.js";

describe("lifecycle hook config schema", () => {
  it("round-trips lifecycleHooks.enabled", () => {
    const set = setConfigValue(emptyConfig(), "lifecycleHooks.enabled", "false");

    assert.equal(configValue(set, "lifecycleHooks.enabled"), "false");
    assert.equal(unsetConfigValue(set, "lifecycleHooks.enabled").lifecycleHooks, undefined);
  });

  it("parses a lifecycleHooks section from a config file", () => {
    const parsed = parseConfigFile({ version: 1, lifecycleHooks: { enabled: "false" } }, "<test>");

    assert.equal(parsed.lifecycleHooks?.enabled, "false");
  });

  it("rejects an unknown lifecycleHooks key", () => {
    assert.throws(
      () => parseConfigFile({ version: 1, lifecycleHooks: { nope: "1" } }, "<test>"),
      /unknown lifecycleHooks key/,
    );
  });

  /**
   * The clone that backs every write used to copy the document section by
   * section, so a section it did not enumerate was dropped before the file was
   * written while `sd config set` still reported success. Setting every key in
   * turn and asserting the whole accumulated document survives is what makes
   * that class of silent loss impossible to reintroduce for any future section.
   */
  it("preserves every configured key when a later key is set", () => {
    const sample = {
      "user.name": "someone",
      "user.email": "someone@example.test",
      "pack.client": "CLIENT",
      "grits.enabled": "false",
      "sidequest.enabled": "false",
      "sidequest.root": "/tmp/sq",
      "sidequest.setup": "off",
      "sidequest.sparse": "src",
      "sidequest.finishCheck": "auto",
      "journal.ringMaxBytes": "11",
      "journal.segmentMaxBytes": "22",
      "journal.outputPreviewCapBytes": "33",
      "journal.undo.maxEntries": "44",
      "journal.undo.maxBytes": "55",
      "journal.undo.minEntries": "66",
      "lifecycleHooks.enabled": "false",
    };

    let config = emptyConfig();
    for (const key of CONFIG_KEYS) {
      config = setConfigValue(config, key, sample[key]);
    }

    for (const key of CONFIG_KEYS) {
      assert.equal(
        configValue(config, key),
        sample[key],
        `expected ${key} to survive every later setConfigValue call`,
      );
    }
  });

  it("preserves every configured key across a file round-trip", () => {
    let config = emptyConfig();
    for (const key of CONFIG_KEYS) {
      config = setConfigValue(config, key, sampleRoundTripValue(key));
    }

    const reparsed = parseConfigFile(JSON.parse(JSON.stringify(config)), "<test>");
    for (const key of CONFIG_KEYS) {
      assert.equal(
        configValue(reparsed, key),
        sampleRoundTripValue(key),
        `expected ${key} to survive a serialize and parse round-trip`,
      );
    }
  });
});

function sampleRoundTripValue(key: ConfigKey): string {
  return key === "grits.enabled" || key === "sidequest.enabled" ? "false" : "7";
}
