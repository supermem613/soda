import assert from "node:assert/strict";
import test from "node:test";
import {
  DEFAULT_SETTINGS,
  normalizePersistedData,
} from "../src/settings.ts";

test(
  "settings migration carries the tightest positive pre-unification cadence onto the single sync interval",
  () => {
    const submitIntervalMinutes = 5;
    const syncIntervalMinutes = 10;
    const normalized = normalizePersistedData({
      settings: {
        submitIntervalMinutes,
        syncIntervalMinutes,
      },
    });

    assert.equal(
      normalized.settings.syncIntervalMinutes,
      Math.min(submitIntervalMinutes, syncIntervalMinutes),
    );

    const allZero = normalizePersistedData({
      settings: {
        submitIntervalMinutes: 0,
        syncIntervalMinutes: 0,
      },
    });
    assert.equal(allZero.settings.syncIntervalMinutes, 0);
  },
);

test(
  "settings migration preserves flat documents and falls back for malformed cadence",
  () => {
    const flat = normalizePersistedData({
      sdPath: "custom-sd",
      submitDescription: "custom checkpoint",
      submitIntervalMinutes: 5,
      syncIntervalMinutes: 10,
    });

    assert.deepEqual(flat.settings, {
      sdPath: "custom-sd",
      submitDescription: "custom checkpoint",
      syncIntervalMinutes: 5,
    });

    const malformed = normalizePersistedData({
      settings: {
        sdPath: 42,
        submitDescription: null,
        submitIntervalMinutes: "5",
        syncIntervalMinutes: null,
      },
      automation: {
        lastSyncSuccess: "invalid",
      },
    });
    assert.deepEqual(malformed, {
      settings: { ...DEFAULT_SETTINGS },
      automation: { lastSyncSuccess: undefined },
    });
  },
);

test(
  "settings migration seeds lastSyncSuccess from legacy lastSubmitSuccess while valid lastSyncSuccess wins",
  () => {
    const legacy = normalizePersistedData({
      automation: {
        lastSubmitSuccess: 100,
      },
    });

    assert.equal(legacy.automation.lastSyncSuccess, 100);

    const current = normalizePersistedData({
      automation: {
        lastSubmitSuccess: 100,
        lastSyncSuccess: 200,
      },
    });
    assert.equal(current.automation.lastSyncSuccess, 200);
  },
);
