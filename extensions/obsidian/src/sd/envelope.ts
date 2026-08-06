import { malformedFailure } from "./failures.ts";
import type { SchemaSummary, SdFailure } from "./types.ts";

type ParseResult<T> = { ok: true; data: T } | { ok: false; failure: SdFailure };

function objectFrom(raw: string): ParseResult<Record<string, unknown>> {
  try {
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      return { ok: false, failure: malformedFailure("sd output is not an object", raw) };
    }
    return { ok: true, data: value as Record<string, unknown> };
  } catch {
    return { ok: false, failure: malformedFailure("sd output is not valid JSON", raw) };
  }
}

export function parseSchemaSummary(raw: string): ParseResult<SchemaSummary> {
  const parsed = objectFrom(raw);
  if (!parsed.ok) return parsed;
  const value = parsed.data;
  if (
    typeof value.schemaVersion !== "number" ||
    typeof value.cliVersion !== "string" ||
    !Array.isArray(value.commandPaths)
  ) {
    return { ok: false, failure: malformedFailure("sd schema summary is malformed", raw) };
  }
  return { ok: true, data: value as unknown as SchemaSummary };
}

export function parseEnvelope<T>(
  raw: string,
): ParseResult<{ ok: boolean; data: T; error?: unknown }> {
  const parsed = objectFrom(raw);
  if (!parsed.ok) return parsed;
  if (typeof parsed.data.ok !== "boolean") {
    return { ok: false, failure: malformedFailure("sd envelope lacks ok", raw) };
  }
  if (parsed.data.schemaVersion !== 2) {
    return {
      ok: false,
      failure: {
        kind: "version",
        message: `Expected schemaVersion 2 but observed ${String(parsed.data.schemaVersion)}.`,
        detail: raw.split(/\r?\n/, 1)[0] ?? "",
      },
    };
  }
  return {
    ok: true,
    data: {
      ok: parsed.data.ok,
      data: parsed.data.data as T,
      error: parsed.data.error,
    },
  };
}
