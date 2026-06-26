import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import {
  type ConfigKey,
  configValue,
  emptyConfig,
  parseConfigFile,
  setConfigValue,
  unsetConfigValue,
} from "../../../src/config/schema.js";
import { blackboxLimitsFromConfig } from "../../../src/config/blackboxLimits.js";

describe("blackbox config schema", () => {
  const keys = [
    "blackbox.ringMaxBytes",
    "blackbox.segmentMaxBytes",
    "blackbox.outputPreviewCapBytes",
  ] as const satisfies readonly ConfigKey[];

  for (const key of keys) {
    it(`round-trips ${key}`, () => {
      const set = setConfigValue(emptyConfig(), key, "123");

      assert.equal(configValue(set, key), "123");
      assert.equal(unsetConfigValue(set, key).blackbox, undefined);
    });
  }

  it("parses valid blackbox values", () => {
    const parsed = parseConfigFile(
      {
        version: 1,
        blackbox: {
          ringMaxBytes: "123",
          segmentMaxBytes: "456",
          outputPreviewCapBytes: "789",
        },
      },
      "config.json",
    );

    assert.deepEqual(parsed.blackbox, {
      ringMaxBytes: "123",
      segmentMaxBytes: "456",
      outputPreviewCapBytes: "789",
    });
  });

  it("rejects unknown blackbox keys", () => {
    assert.throws(
      () => parseConfigFile({ version: 1, blackbox: { extra: "123" } }, "config.json"),
      /unknown blackbox key "extra"/,
    );
  });

  it("rejects non-string blackbox values", () => {
    assert.throws(
      () => parseConfigFile({ version: 1, blackbox: { ringMaxBytes: 123 } }, "config.json"),
      /field "blackbox\.ringMaxBytes" must be a string/,
    );
  });
});

describe("blackboxLimitsFromConfig", () => {
  it("maps valid numeric strings to limits fields", () => {
    const values: Partial<Record<ConfigKey, string>> = {
      "blackbox.ringMaxBytes": "123",
      "blackbox.segmentMaxBytes": "456",
      "blackbox.outputPreviewCapBytes": "789",
    };

    assert.deepEqual(blackboxLimitsFromConfig((key) => values[key]), {
      RING_MAX_BYTES: 123,
      SEGMENT_MAX_BYTES: 456,
      OUTPUT_PREVIEW_CAP_BYTES: 789,
    });
  });

  it("omits missing keys", () => {
    assert.deepEqual(blackboxLimitsFromConfig(() => undefined), {});
  });

  it("omits invalid values without throwing", () => {
    const invalidValues = ["0", "-5", "abc", "", "9007199254740993"];

    for (const invalidValue of invalidValues) {
      assert.doesNotThrow(() =>
        blackboxLimitsFromConfig((key) =>
          key === "blackbox.ringMaxBytes" ? invalidValue : undefined,
        ),
      );
      assert.deepEqual(
        blackboxLimitsFromConfig((key) =>
          key === "blackbox.ringMaxBytes" ? invalidValue : undefined,
        ),
        {},
      );
    }
  });

  it("does not throw when reading config fails", () => {
    assert.doesNotThrow(() =>
      blackboxLimitsFromConfig(() => {
        throw new Error("boom");
      }),
    );
    assert.deepEqual(
      blackboxLimitsFromConfig(() => {
        throw new Error("boom");
      }),
      {},
    );
  });
});
