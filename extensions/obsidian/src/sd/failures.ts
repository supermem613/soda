import type { SdFailure } from "./types.ts";

function textFrom(error: unknown): string {
  if (typeof error === "string") return error;
  if (error && typeof error === "object") {
    const value = error as { code?: unknown; message?: unknown; hint?: unknown };
    return [value.code, value.message, value.hint].filter((part) => typeof part === "string").join(" ");
  }
  return "Unknown sd failure";
}

function pluginMessage(message: string): string {
  return message.replace(/\/\/depot\//g, "");
}

export function malformedFailure(message: string, raw: string): SdFailure {
  return { kind: "unknown", message, detail: raw.split(/\r?\n/, 1)[0] ?? "" };
}

export function classifyEnvelopeFailure(error: unknown, raw: string): SdFailure {
  const text = textFrom(error);
  const lower = text.toLowerCase();
  // Match Soda's remote-sync preflight block before generic "conflict" so a
  // dirty vault note whose path contains "conflict" is not misclassified.
  const kind = lower.includes("block remote synchronization")
    ? "blocked"
    : lower.includes("conflict")
      ? "conflict"
      : lower.includes("blocked") ||
          lower.includes("locked") ||
          lower.includes("staged changes in the git index")
        ? "blocked"
        : "unknown";
  return {
    kind,
    message: pluginMessage(text || "sd command failed."),
    detail: raw.split(/\r?\n/, 1)[0] ?? "",
  };
}
