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
import { journalLimitsFromConfig } from "../../../src/config/journalLimits.js";

describe("journal config schema", () => {
  const keys = [
    "journal.ringMaxBytes",
    "journal.segmentMaxBytes",
    "journal.outputPreviewCapBytes",
  ] as const satisfies readonly ConfigKey[];

  for (const key of keys) {
    it(`round-trips ${key}`, () => {
      const set = setConfigValue(emptyConfig(), key, "123");

      assert.equal(configValue(set, key), "123");
      assert.equal(unsetConfigValue(set, key).journal, undefined);
    });
  }

  it("parses valid journal values", () => {
    const parsed = parseConfigFile(
      {
        version: 1,
        journal: {
          ringMaxBytes: "123",
          segmentMaxBytes: "456",
          outputPreviewCapBytes: "789",
        },
      },
      "config.json",
    );

    assert.deepEqual(parsed.journal, {
      ringMaxBytes: "123",
      segmentMaxBytes: "456",
      outputPreviewCapBytes: "789",
    });
  });

  it("rejects unknown journal keys", () => {
    assert.throws(
      () => parseConfigFile({ version: 1, journal: { extra: "123" } }, "config.json"),
      /unknown journal key "extra"/,
    );
  });

  it("migrates legacy blackbox values into journal values", () => {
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

    assert.deepEqual(parsed, {
      version: 1,
      journal: {
        ringMaxBytes: "123",
        segmentMaxBytes: "456",
        outputPreviewCapBytes: "789",
      },
    });
  });

  it("rejects non-string journal values", () => {
    assert.throws(
      () => parseConfigFile({ version: 1, journal: { ringMaxBytes: 123 } }, "config.json"),
      /field "journal\.ringMaxBytes" must be a string/,
    );
  });
});

describe("journalLimitsFromConfig", () => {
  it("maps valid numeric strings to limits fields", () => {
    const values: Partial<Record<ConfigKey, string>> = {
      "journal.ringMaxBytes": "123",
      "journal.segmentMaxBytes": "456",
      "journal.outputPreviewCapBytes": "789",
    };

    assert.deepEqual(journalLimitsFromConfig((key) => values[key]), {
      RING_MAX_BYTES: 123,
      SEGMENT_MAX_BYTES: 456,
      OUTPUT_PREVIEW_CAP_BYTES: 789,
    });
  });

  it("omits missing keys", () => {
    assert.deepEqual(journalLimitsFromConfig(() => undefined), {});
  });

  it("omits invalid values without throwing", () => {
    const invalidValues = ["0", "-5", "abc", "", "9007199254740993"];

    for (const invalidValue of invalidValues) {
      assert.doesNotThrow(() =>
        journalLimitsFromConfig((key) => (key === "journal.ringMaxBytes" ? invalidValue : undefined)),
      );
      assert.deepEqual(
        journalLimitsFromConfig((key) => (key === "journal.ringMaxBytes" ? invalidValue : undefined)),
        {},
      );
    }
  });

  it("does not throw when reading config fails", () => {
    assert.doesNotThrow(() =>
      journalLimitsFromConfig(() => {
        throw new Error("boom");
      }),
    );
    assert.deepEqual(
      journalLimitsFromConfig(() => {
        throw new Error("boom");
      }),
      {},
    );
  });
});
