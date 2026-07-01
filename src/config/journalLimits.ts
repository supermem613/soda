import type { JournalLimits } from "../journal/log.js";
import type { ConfigKey } from "./schema.js";

export function journalLimitsFromConfig(get: (key: ConfigKey) => string | undefined): Partial<JournalLimits> {
  const limits: Partial<JournalLimits> = {};

  const ringMaxBytes = positiveInteger(getConfigValue(get, "journal.ringMaxBytes"));
  if (ringMaxBytes !== undefined) {
    limits.RING_MAX_BYTES = ringMaxBytes;
  }

  const segmentMaxBytes = positiveInteger(getConfigValue(get, "journal.segmentMaxBytes"));
  if (segmentMaxBytes !== undefined) {
    limits.SEGMENT_MAX_BYTES = segmentMaxBytes;
  }

  const outputPreviewCapBytes = positiveInteger(getConfigValue(get, "journal.outputPreviewCapBytes"));
  if (outputPreviewCapBytes !== undefined) {
    limits.OUTPUT_PREVIEW_CAP_BYTES = outputPreviewCapBytes;
  }

  return limits;
}

function getConfigValue(get: (key: ConfigKey) => string | undefined, key: ConfigKey): string | undefined {
  try {
    return get(key);
  } catch {
    return undefined;
  }
}

function positiveInteger(value: string | undefined): number | undefined {
  if (value === undefined) {
    return undefined;
  }
  const parsed = Number(value);
  if (!Number.isFinite(parsed) || !Number.isSafeInteger(parsed) || parsed <= 0) {
    return undefined;
  }
  return parsed;
}
