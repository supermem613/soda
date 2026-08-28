import type { JournalRecord } from "./types.js";
import { fs } from "../platform/hostFs.js";
import { join } from "node:path";
import { RING_MAX_BYTES, SEGMENT_MAX_BYTES, OUTPUT_PREVIEW_CAP_BYTES } from "./limits.js";

const INITIAL_SEGMENT = "0000000001.ndjson";

export type JournalLimits = {
  RING_MAX_BYTES: number;
  SEGMENT_MAX_BYTES: number;
  OUTPUT_PREVIEW_CAP_BYTES: number;
};

type Segment = {
  name: string;
  path: string;
  bytes: number;
};

export function appendRecord(dir: string, record: JournalRecord, limits?: Partial<JournalLimits>): void {
  try {
    fs.mkdirSync(dir, { recursive: true });
    const resolvedLimits = resolveLimits(limits);
    const line = `${JSON.stringify(capForPersist(record, resolvedLimits))}\n`;
    const lineBytes = Buffer.byteLength(line, "utf8");
    const active = listSegments(dir).at(-1);
    const activeName =
      active === undefined || active.bytes + lineBytes > resolvedLimits.SEGMENT_MAX_BYTES
        ? nextSegmentName(active?.name)
        : active.name;

    // One complete line write keeps this recorder cheap. Concurrent processes may
    // still interleave lines, which is acceptable for this best-effort forensic tier.
    fs.appendFileSync(join(dir, activeName), line, "utf8");
    evictOldSegments(dir, resolvedLimits);
  } catch {
    // Fail-open: recording must never affect or slow the command. Drop the
    // record on any fs error rather than surfacing it to the caller.
  }
}

function capForPersist(record: JournalRecord, limits: JournalLimits): JournalRecord {
  // The log is local-only and stores raw bytes. The single persist-time transform
  // is bounding outputPreview so the ring stays space-efficient; no redaction.
  if (record.type !== "end" || record.outputPreview === undefined) {
    return record;
  }
  return {
    ...record,
    outputPreview: truncateUtf8(record.outputPreview, limits.OUTPUT_PREVIEW_CAP_BYTES),
  };
}

function truncateUtf8(s: string, maxBytes: number): string {
  if (maxBytes <= 0) {
    return "";
  }
  let bytes = 0;
  let result = "";
  for (const char of s) {
    const charBytes = Buffer.byteLength(char, "utf8");
    if (bytes + charBytes > maxBytes) {
      break;
    }
    bytes += charBytes;
    result += char;
  }
  return result;
}

export function readRecords(dir: string, limit?: number): JournalRecord[] {
  if (limit !== undefined && limit <= 0) {
    return [];
  }
  try {
    const records: JournalRecord[] = [];
    for (const segment of listSegments(dir).reverse()) {
      const lines = fs.readFileSync(segment.path, "utf8").split(/\r?\n/).filter(Boolean);
      for (const line of lines.reverse()) {
        try {
          records.push(/* SAFETY: asserted as JournalRecord. */ JSON.parse(line) as JournalRecord);
          if (limit !== undefined && records.length >= limit) {
            return records;
          }
        } catch {
          // Corruption isolation: skip a partially written or malformed line
          // instead of failing the whole read.
        }
      }
    }
    return records;
  } catch {
    return [];
  }
}

export function readLatest(dir: string): JournalRecord | null {
  return readRecords(dir, 1)[0] ?? null;
}

function resolveLimits(limits?: Partial<JournalLimits>): JournalLimits {
  return {
    RING_MAX_BYTES: limits?.RING_MAX_BYTES ?? RING_MAX_BYTES,
    SEGMENT_MAX_BYTES: limits?.SEGMENT_MAX_BYTES ?? SEGMENT_MAX_BYTES,
    OUTPUT_PREVIEW_CAP_BYTES: limits?.OUTPUT_PREVIEW_CAP_BYTES ?? OUTPUT_PREVIEW_CAP_BYTES,
  };
}

function listSegments(dir: string): Segment[] {
  try {
    return fs.readdirSync(dir)
      .filter((name) => name.endsWith(".ndjson"))
      .sort()
      .flatMap((name): Segment[] => {
        try {
          const path = join(dir, name);
          const stat = fs.statSync(path);
          return stat.isFile() ? [{ name, path, bytes: stat.size }] : [];
        } catch {
          return [];
        }
      });
  } catch {
    return [];
  }
}

function nextSegmentName(activeName?: string): string {
  if (activeName === undefined) {
    return INITIAL_SEGMENT;
  }
  const activeCounter = Number.parseInt(activeName.slice(0, activeName.indexOf(".")), 10);
  const nextCounter = Number.isFinite(activeCounter) ? activeCounter + 1 : 1;
  return `${String(nextCounter).padStart(10, "0")}.ndjson`;
}

function evictOldSegments(dir: string, limits: JournalLimits): void {
  try {
    let segments = listSegments(dir);
    const activeName = segments.at(-1)?.name;
    let totalBytes = segments.reduce((total, segment) => total + segment.bytes, 0);

    for (const segment of segments) {
      if (totalBytes <= limits.RING_MAX_BYTES || segment.name === activeName) {
        continue;
      }
      try {
        fs.unlinkSync(segment.path);
        totalBytes -= segment.bytes;
      } catch {
        // A segment we cannot delete right now is retried on the next append.
      }
      segments = listSegments(dir);
      if (segments.length <= 1) {
        break;
      }
    }
  } catch {
    // Fail-open: eviction is best-effort and must never affect the command.
  }
}
