import type { ResultSet } from "../domain/ResultSet.js";
import type { OutputFormat } from "../domain/types.js";
import { SodaError } from "../errors.js";

export function formatResult(rs: ResultSet, fmt: OutputFormat): string {
  switch (fmt) {
    case "text":
      return formatText(rs);
    case "ztag":
      return formatZtag(rs);
    case "json":
      return formatJson(rs);
    case "marshal":
      throw new SodaError({
        sdMessage: "soda: -G marshal output not implemented in this release.",
        hint: "Use -Mj for JSON or -ztag for tagged output.",
      });
  }
}

function formatText(rs: ResultSet): string {
  const out: string[] = [];
  for (const rec of rs.records) {
    if (rec.sdText !== undefined) {
      out.push(rec.sdText);
      continue;
    }
    const parts: string[] = [];
    for (const f of rec.fields) {
      parts.push(String(f.value));
    }
    out.push(parts.join(" "));
  }
  return out.length === 0 ? "" : out.join("\n") + "\n";
}

function formatZtag(rs: ResultSet): string {
  const out: string[] = [];
  for (const rec of rs.records) {
    for (const f of rec.fields) {
      out.push(`... ${f.tag} ${f.value}`);
    }
    out.push("");
  }
  return out.length === 0 ? "" : out.join("\n");
}

type JsonScalar = string | number | boolean;

function formatJson(rs: ResultSet): string {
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
