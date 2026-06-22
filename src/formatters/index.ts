import type { ResultSet } from "../domain/ResultSet.js";
import { SodaError } from "../errors.js";

type JsonScalar = string | number | boolean | null;

/**
 * soda is JSON-only. Every command result is a `{ ok, command, data }`
 * envelope. There is no human / tagged / marshal rendering; `--help` and usage
 * screens are the sole text surface and are produced by commander, not here.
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
  return JSON.stringify({ ok: true, command: rs.command, data }) + "\n";
}

export function formatErrorJson(command: string, error: SodaError): string {
  return (
    JSON.stringify({
      ok: false,
      command,
      error: error.sdMessage,
      hint: error.hint,
    }) + "\n"
  );
}
