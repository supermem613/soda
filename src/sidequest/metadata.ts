import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";
/**
 * Opaque sidequest metadata bag. soda stores string pairs and enforces size
 * bounds only. Key meaning belongs to skills/agency, never to soda product code.
 *
 * Caps below are provisional A4 defaults (1 KiB key/value). phase-3 measures
 * list cost and may replace the numbers; keep the measurement note beside any
 * changed constant.
 */

/** Provisional per-key UTF-8 byte cap (A4: ~1KB). Measured in phase-3 budget. */
export const SIDEQUEST_METADATA_MAX_KEY_BYTES = 1024;
/** Provisional per-value UTF-8 byte cap (A4: ~1KB). Measured in phase-3 budget. */
export const SIDEQUEST_METADATA_MAX_VALUE_BYTES = 1024;
/** Provisional pair-count budget until phase-3 measurement lands. */
export const SIDEQUEST_METADATA_MAX_PAIRS = 32;
/** Provisional total UTF-8 key+value budget until phase-3 measurement lands. */
export const SIDEQUEST_METADATA_MAX_TOTAL_BYTES = 16 * 1024;

export type SidequestMetadata = Record<string, string>;

export type ValidateSidequestMetadataResult =
  | { ok: true; metadata: SidequestMetadata | undefined }
  | { ok: false; reason: string };

function utf8Bytes(text: string): number {
  return Buffer.byteLength(text, "utf8");
}

/**
 * Validate an opaque metadata bag. Missing/null/empty normalizes to undefined
 * (do not persist an empty object). Any violation refuses the whole write.
 */
export function validateSidequestMetadata<TUnparsed>(input: TUnparsed): ValidateSidequestMetadataResult {
  if (input === undefined || input === null) {
    return { ok: true, metadata: undefined };
  }
  if (!isObjectOrNull(input) || Array.isArray(input)) {
    return { ok: false, reason: "sidequest metadata must be an object of string pairs" };
  }

  const entries = Object.entries(input);
  if (entries.length === 0) {
    return { ok: true, metadata: undefined };
  }
  if (entries.length > SIDEQUEST_METADATA_MAX_PAIRS) {
    return {
      ok: false,
      reason: `sidequest metadata pair count ${entries.length} exceeds limit ${SIDEQUEST_METADATA_MAX_PAIRS}`,
    };
  }

  const metadata: SidequestMetadata = {};
  let total = 0;
  for (const [key, value] of entries) {
    if (!isRuntimeString(key) || key.length === 0) {
      return { ok: false, reason: "sidequest metadata keys must be non-empty strings" };
    }
    if (!isRuntimeString(value)) {
      return { ok: false, reason: `sidequest metadata value for key ${key} must be a string` };
    }
    const keyBytes = utf8Bytes(key);
    if (keyBytes > SIDEQUEST_METADATA_MAX_KEY_BYTES) {
      return {
        ok: false,
        reason: `sidequest metadata key exceeds per-key byte cap ${SIDEQUEST_METADATA_MAX_KEY_BYTES}`,
      };
    }
    const valueBytes = utf8Bytes(value);
    if (valueBytes > SIDEQUEST_METADATA_MAX_VALUE_BYTES) {
      return {
        ok: false,
        reason: `sidequest metadata value exceeds per-value byte cap ${SIDEQUEST_METADATA_MAX_VALUE_BYTES}`,
      };
    }
    total += keyBytes + valueBytes;
    if (total > SIDEQUEST_METADATA_MAX_TOTAL_BYTES) {
      return {
        ok: false,
        reason: `sidequest metadata total UTF-8 bytes exceed budget ${SIDEQUEST_METADATA_MAX_TOTAL_BYTES}`,
      };
    }
    metadata[key] = value;
  }
  return { ok: true, metadata };
}

/** Parse one CLI `key=value` token. First `=` separates key from value. */
type ParseMetadataAssignmentResultContract = { key: string; value: string };
export function parseMetadataAssignment(raw: string): ParseMetadataAssignmentResultContract {
  const eq = raw.indexOf("=");
  if (eq <= 0) {
    throw new Error(`invalid metadata pair '${raw}'; expected key=value`);
  }
  return { key: raw.slice(0, eq), value: raw.slice(eq + 1) };
}

/**
 * Build a bag from CLI pairs. Later pairs win on duplicate keys. Validates once.
 */
export function metadataFromAssignments(rawPairs: string[]): ValidateSidequestMetadataResult {
  if (rawPairs.length === 0) {
    return { ok: true, metadata: undefined };
  }
  const bag: SidequestMetadata = {};
  for (const raw of rawPairs) {
    const { key, value } = parseMetadataAssignment(raw);
    bag[key] = value;
  }
  return validateSidequestMetadata(bag);
}

/** Read path: missing field is an empty bag. Never throws on absence. */
export function readSidequestMetadata(entry: { metadata?: SidequestMetadata } | null | undefined) {
  if (!entry || entry.metadata === undefined || entry.metadata === null) {
    return {};
  }
  if (!isObjectOrNull(entry.metadata) || Array.isArray(entry.metadata)) {
    return {};
  }
  const out: SidequestMetadata = {};
  for (const [key, value] of Object.entries(entry.metadata)) {
    if (isRuntimeString(key) && isRuntimeString(value)) {
      out[key] = value;
    }
  }
  return out;
}

/** Write path: omit empty bags so the registry stays tidy. */
export function metadataFieldForWrite(metadata: SidequestMetadata | undefined): SidequestMetadata | undefined {
  if (!metadata || Object.keys(metadata).length === 0) {
    return undefined;
  }
  return metadata;
}

export interface MetadataMutation {
  set?: SidequestMetadata;
  unset?: string[];
  clear?: boolean;
  /** CAS: each pair must already equal the current bag value. */
  ifMatch?: SidequestMetadata;
}

export type MetadataMutationResult =
  | { ok: true; metadata: SidequestMetadata | undefined }
  | { ok: false; reason: string; casFailed?: boolean };

/**
 * Apply a mutation to the current bag. CAS failures refuse the whole write.
 * Result is re-validated against the same bounds as create-time writes.
 */
export function applyMetadataMutation(
  current: SidequestMetadata | undefined,
  mutation: MetadataMutation,
): MetadataMutationResult {
  const base = { ...(current ?? {}) };
  if (mutation.ifMatch) {
    for (const [key, expected] of Object.entries(mutation.ifMatch)) {
      const actual = base[key];
      if (actual !== expected) {
        return {
          ok: false,
          casFailed: true,
          reason: `sidequest metadata CAS failed for key ${key}: expected ${JSON.stringify(expected)}, found ${actual === undefined ? "<absent>" : JSON.stringify(actual)}`,
        };
      }
    }
  }
  let next: SidequestMetadata = mutation.clear ? {} : { ...base };
  if (mutation.unset) {
    for (const key of mutation.unset) {
      delete next[key];
    }
  }
  if (mutation.set) {
    Object.assign(next, mutation.set);
  }
  const validated = validateSidequestMetadata(next);
  if (!validated.ok) {
    return validated;
  }
  return { ok: true, metadata: validated.metadata };
}

/** Stable JSON object for list/show emission (sorted keys). */
export function metadataForEmit(metadata: SidequestMetadata | undefined): SidequestMetadata | null {
  const bag = metadata ?? {};
  const keys = Object.keys(bag).sort((a, b) => a.localeCompare(b));
  if (keys.length === 0) {
    return null;
  }
  const out: SidequestMetadata = {};
  for (const key of keys) {
    out[key] = bag[key];
  }
  return out;
}
