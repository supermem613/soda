import {
  SIDEQUEST_METADATA_MAX_KEY_BYTES,
  SIDEQUEST_METADATA_MAX_PAIRS,
  SIDEQUEST_METADATA_MAX_TOTAL_BYTES,
  SIDEQUEST_METADATA_MAX_VALUE_BYTES,
  validateSidequestMetadata,
  type SidequestMetadata,
} from "../sidequest/metadata.js";
import { mutateGlobalSidequests, readGlobalSidequests } from "../workspace/globalSidequests.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";

export type MetadataHygieneClass = "invalid-pair" | "oversized-bag" | "orphan-bag";

export interface MetadataHygieneFinding {
  entryName: string;
  className: MetadataHygieneClass;
  detail: string;
}

export interface MetadataHygieneRepair {
  repaired: string[];
  findings: MetadataHygieneFinding[];
}

function utf8Bytes(text: string): number {
  return Buffer.byteLength(text, "utf8");
}

function classifyInvalid<TUnparsed>(entryName: string, metadata: TUnparsed): MetadataHygieneFinding[] {
  const findings: MetadataHygieneFinding[] = [];
  if (metadata === undefined) {
    return findings;
  }
  if (metadata === null || !isObjectOrNull(metadata) || Array.isArray(metadata)) {
    findings.push({
      entryName,
      className: "invalid-pair",
      detail: "metadata is not an object of string pairs",
    });
    return findings;
  }

  const entries = Object.entries(/* SAFETY: asserted as JsonObject. */ metadata as JsonObject);
  if (entries.length === 0) {
    findings.push({
      entryName,
      className: "orphan-bag",
      detail: "empty metadata object should be omitted",
    });
    return findings;
  }

  let total = 0;
  let pairIssues = 0;
  for (const [key, value] of entries) {
    if (!isRuntimeString(key) || key.length === 0 || !isRuntimeString(value)) {
      pairIssues += 1;
      continue;
    }
    const keyBytes = utf8Bytes(key);
    const valueBytes = utf8Bytes(value);
    if (keyBytes > SIDEQUEST_METADATA_MAX_KEY_BYTES || valueBytes > SIDEQUEST_METADATA_MAX_VALUE_BYTES) {
      pairIssues += 1;
    }
    total += keyBytes + valueBytes;
  }

  if (pairIssues > 0) {
    findings.push({
      entryName,
      className: "invalid-pair",
      detail: `${pairIssues} metadata pair(s) are non-string or over per-key/per-value caps`,
    });
  }
  if (entries.length > SIDEQUEST_METADATA_MAX_PAIRS || total > SIDEQUEST_METADATA_MAX_TOTAL_BYTES) {
    findings.push({
      entryName,
      className: "oversized-bag",
      detail: `metadata exceeds pair count or total byte budget`,
    });
  }

  // Orphan bags: present on terminal orphaned husks after finish/abandon clear path failed.
  return findings;
}

/**
 * Audit opaque sidequest metadata without mutating the registry.
 * Classes: invalid-pair | oversized-bag | orphan-bag.
 */
export function auditSidequestMetadata(homeDir: string | undefined): MetadataHygieneFinding[] {
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return [];
  }
  const findings: MetadataHygieneFinding[] = [];
  for (const entry of Object.values(registry.sidequests)) {
    const entryFindings = classifyInvalid(entry.name, entry.metadata);
    if (entry.state === "orphaned" && entry.metadata !== undefined) {
      entryFindings.push({
        entryName: entry.name,
        className: "orphan-bag",
        detail: "orphaned sidequest still carries run metadata",
      });
    }
    findings.push(...entryFindings);
  }
  return findings.sort((a, b) => a.entryName.localeCompare(b.entryName) || a.className.localeCompare(b.className));
}

/**
 * Repair metadata findings surgically: drop offending pairs / clear orphan bags.
 * Never deletes a sidequest entry, worktree, or stream.
 */
export async function repairSidequestMetadata(homeDir: string | undefined): Promise<MetadataHygieneRepair> {
  const before = auditSidequestMetadata(homeDir);
  if (before.length === 0) {
    return { repaired: [], findings: [] };
  }
  const repaired = new Set<string>();
  await mutateGlobalSidequests(homeDir, (registry) => {
    for (const finding of before) {
      const entry = registry.sidequests[finding.entryName];
      if (!entry) {
        continue;
      }
      if (finding.className === "orphan-bag") {
        delete entry.metadata;
        repaired.add(entry.name);
        continue;
      }
      if (entry.metadata === undefined) {
        continue;
      }
      if (!isObjectOrNull(entry.metadata) || Array.isArray(entry.metadata)) {
        delete entry.metadata;
        repaired.add(entry.name);
        continue;
      }
      const cleaned: SidequestMetadata = {};
      for (const [key, value] of Object.entries(entry.metadata)) {
        if (!isRuntimeString(key) || key.length === 0 || !isRuntimeString(value)) {
          continue;
        }
        if (utf8Bytes(key) > SIDEQUEST_METADATA_MAX_KEY_BYTES) {
          continue;
        }
        if (utf8Bytes(value) > SIDEQUEST_METADATA_MAX_VALUE_BYTES) {
          continue;
        }
        cleaned[key] = value;
      }
      // Re-validate; if still over pair/total budget, drop pairs until valid.
      let candidate = cleaned;
      while (true) {
        const validated = validateSidequestMetadata(candidate);
        if (validated.ok) {
          if (validated.metadata === undefined) {
            delete entry.metadata;
          } else {
            entry.metadata = validated.metadata;
          }
          repaired.add(entry.name);
          break;
        }
        const keys = Object.keys(candidate).sort((a, b) => a.localeCompare(b));
        if (keys.length === 0) {
          delete entry.metadata;
          repaired.add(entry.name);
          break;
        }
        // Drop one pair at a time (sorted) until the bag fits; never remove the entry.
        delete candidate[keys[keys.length - 1]];
        candidate = { ...candidate };
      }
    }
  });
  return {
    repaired: [...repaired].sort((a, b) => a.localeCompare(b)),
    findings: before,
  };
}
