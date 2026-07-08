import type { ResultSet } from "../domain/ResultSet.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { SodaError } from "../errors.js";

type JsonScalar = string | number | boolean | null;

/**
 * Wire-contract version. Bump on any breaking change to the envelope or to any
 * command's `data` shape so consumers can gate on it.
 */
export const SCHEMA_VERSION = 2;

/**
 * Milliseconds of command execution. `performance.now()` is measured from
 * process start (its time origin), so reading it at the emit site yields the
 * wall time from process entry to output without threading a start timestamp
 * through every call. It is a coarse, startup-dominated number meant for
 * relative perf tracking during testing, not a precise handler benchmark.
 */
function elapsedMs(): number {
  return Math.round(performance.now());
}

/**
 * The one success-envelope chokepoint. Every command that produces data routes
 * through here so `schemaVersion` and `timingMs` are stamped uniformly. Both
 * are appended after `command` so the trailing `data` stays the focus of a
 * snapshot diff. `timingMs` is non-deterministic and is scrubbed by the golden
 * normalizer.
 */
export function successEnvelope(command: string, data: unknown): string {
  return (
    JSON.stringify({ ok: true, command, schemaVersion: SCHEMA_VERSION, timingMs: elapsedMs(), data }) + "\n"
  );
}

/**
 * soda is JSON-only. A flat ResultSet renders to a `data` array of records;
 * each record is an ordered list of `{ tag, value }` fields. Hierarchical
 * commands return a StructuredResult instead and set `data` directly. `--help`
 * and usage screens are the sole text surface and are produced by commander,
 * not here.
 */
export function formatResult(rs: ResultSet): string {
  const data = rs.records.map((rec) => {
    const obj: Record<string, JsonScalar | JsonScalar[]> = {};
    for (const f of rec.fields) {
      // Repeated tags within a record (e.g. several depotFile entries) must not
      // overwrite each other. Last-write-wins silently drops data an agent
      // would trust, so duplicates accumulate into an array and the payload
      // stays lossless. Single-valued tags remain scalars.
      if (Object.prototype.hasOwnProperty.call(obj, f.tag)) {
        const existing = obj[f.tag];
        if (Array.isArray(existing)) {
          existing.push(f.value);
        } else {
          obj[f.tag] = [existing, f.value];
        }
      } else {
        obj[f.tag] = f.value;
      }
    }
    return obj;
  });
  return successEnvelope(rs.command, data);
}

export function formatStructured(result: StructuredResult): string {
  return successEnvelope(result.command, result.data);
}

export function formatResultOrStructured(result: ResultSet | StructuredResult): string {
  return result instanceof StructuredResult ? formatStructured(result) : formatResult(result);
}

export interface StructuredErrorEnvelopeDetails {
  missingParameter?: string;
  schema?: string;
  help?: string;
}

function addStructuredErrorDetails(
  payload: Record<string, unknown>,
  details?: StructuredErrorEnvelopeDetails,
): Record<string, unknown> {
  if (details?.missingParameter !== undefined) {
    payload.missingParameter = details.missingParameter;
  }
  if (details?.schema !== undefined) {
    payload.schema = details.schema;
  }
  if (details?.help !== undefined) {
    payload.help = details.help;
  }
  return payload;
}

export function formatErrorJson(command: string, error: SodaError, details?: StructuredErrorEnvelopeDetails): string {
  const payload = addStructuredErrorDetails(
    {
      ok: false,
      command,
      schemaVersion: SCHEMA_VERSION,
      timingMs: elapsedMs(),
      error: error.sdMessage,
      hint: error.hint,
      ...(error.detail !== undefined ? { detail: error.detail } : {}),
    },
    details,
  );
  return JSON.stringify(payload) + "\n";
}

/**
 * Error envelope for the raw emit sites that do not have a SodaError in hand:
 * commander parse failures and the self-update command. Keeps `schemaVersion`
 * and `timingMs` consistent with the formatter chokepoint.
 */
export function formatRawError(
  command: string,
  message: string,
  hint: string,
  details?: StructuredErrorEnvelopeDetails,
): string {
  const payload = addStructuredErrorDetails(
    { ok: false, command, schemaVersion: SCHEMA_VERSION, timingMs: elapsedMs(), error: message, hint },
    details,
  );
  return JSON.stringify(payload) + "\n";
}
