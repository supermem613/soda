import type { SdFailure } from "./types.ts";

function textFrom(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object") {
    const value = error as { code?: unknown; message?: unknown; hint?: unknown };
    return [value.code, value.message, value.hint].filter((part) => typeof part === "string").join(" ");
  }
  return "Unknown sd failure";
}

export function malformedFailure(message: string, raw: string): SdFailure {
  return { kind: "unknown", message, detail: raw.split(/\r?\n/, 1)[0] ?? "" };
}

export function classifyEnvelopeFailure(error: unknown, raw: string): SdFailure {
  const text = textFrom(error);
  const lower = text.toLowerCase();
  const kind = lower.includes("conflict")
    ? "conflict"
    : lower.includes("blocked") || lower.includes("locked")
      ? "blocked"
      : "unknown";
  return { kind, message: text || "sd command failed.", detail: raw.split(/\r?\n/, 1)[0] ?? "" };
}
