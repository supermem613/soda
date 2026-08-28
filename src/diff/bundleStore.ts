import crypto from "node:crypto";
import type { SdDiffContentReference } from "../domain/types.js";
import type { JsonObject, JsonValue } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

export interface DiffBundleStoreEntry {
  kind: "inline" | "opaque";
  content: string;
  path: string;
  encoding: "utf8" | "base64";
  sha256: string;
  size: number;
}

export interface DiffBundleStore {
  entries: Record<string, DiffBundleStoreEntry>;
}

export interface DiffBundleReference extends Record<string, unknown> {
  kind: "bundleRef";
  ref: string;
  path: string;
  encoding: "utf8" | "base64";
  sha256: string;
  size: number;
}

const INLINE_MAX_BYTES = 16 * 1024;

export function createBundleStore(): DiffBundleStore {
  return { entries: {} };
}

export function buildContentReference(
  bytes: Buffer | undefined,
  depotPath: string,
  fallbackPath: string,
  bundleStore?: DiffBundleStore,
): SdDiffContentReference | null {
  if (!bytes) {
    return null;
  }
  const sha256 = crypto.createHash("sha256").update(bytes).digest("hex");
  const size = bytes.length;
  if (shouldInlineContent(bytes)) {
    return /* SAFETY: asserted as SdDiffContentReference. */ {
      kind: "inline",
      content: bytes.toString("utf8"),
      path: depotPath,
      encoding: "utf8",
      sha256,
      size,
    } as SdDiffContentReference;
  }

  const store = bundleStore ?? createBundleStore();
  const ref = `content:${sha256}:${size}`;
  const entry = store.entries[ref];
  if (!entry) {
    const isText = !bytes.includes(0);
    store.entries[ref] = {
      kind: isText ? "inline" : "opaque",
      content: isText ? bytes.toString("utf8") : bytes.toString("base64"),
      path: fallbackPath,
      encoding: isText ? "utf8" : "base64",
      sha256,
      size,
    };
  }
  return /* SAFETY: asserted as SdDiffContentReference. */ {
    kind: "bundleRef",
    ref,
    path: fallbackPath,
    encoding: bytes.includes(0) ? "base64" : "utf8",
    sha256,
    size,
  } as SdDiffContentReference;
}

export function toTextContent(bytes: Buffer | undefined): string | null {
  if (!bytes || !shouldInlineContent(bytes)) {
    return null;
  }
  return bytes.toString("utf8");
}

/**
 * Inline the full text of a blob regardless of size, used where the consumer
 * needs the whole file rather than a size-bounded preview (the vdiff visual diff
 * renders complete files). Still returns null for binary content so callers fall
 * back to the opaque path.
 */
export function toFullText(bytes: Buffer | undefined): string | null {
  if (!bytes || bytes.includes(0)) {
    return null;
  }
  return bytes.toString("utf8");
}

export function resolveContentReferences<T>(value: T, bundleStore?: DiffBundleStore): T {
  return /* SAFETY: asserted as T. */ resolveContentReferencesImpl(value, bundleStore) as T;
}

function readDiffBundleStore(value: JsonValue | undefined): DiffBundleStore | undefined {
  if (!value || Array.isArray(value) || !isObjectOrNull(value)) {
    return undefined;
  }
  const rawEntries = value.entries;
  if (!rawEntries || Array.isArray(rawEntries) || !isObjectOrNull(rawEntries)) {
    return undefined;
  }
  const entries: Record<string, DiffBundleStoreEntry> = {};
  for (const [key, rawEntry] of Object.entries(rawEntries)) {
    if (!rawEntry || Array.isArray(rawEntry) || !isObjectOrNull(rawEntry)) {
      continue;
    }
    const kind = rawEntry.kind;
    const encoding = rawEntry.encoding;
    if ((kind !== "inline" && kind !== "opaque") || (encoding !== "utf8" && encoding !== "base64")) {
      continue;
    }
    if (!isRuntimeString(rawEntry.content) || !isRuntimeString(rawEntry.path) || !isRuntimeString(rawEntry.sha256) || !isRuntimeNumber(rawEntry.size)) {
      continue;
    }
    entries[key] = {
      kind,
      content: rawEntry.content,
      path: rawEntry.path,
      encoding,
      sha256: rawEntry.sha256,
      size: rawEntry.size,
    };
  }
  return { entries };
}

function resolveContentReferencesImpl<TUnparsed>(value: TUnparsed, bundleStore?: DiffBundleStore): JsonValue {
  if (Array.isArray(value)) {
    return value.map((item) => resolveContentReferencesImpl(item, bundleStore));
  }
  if (value && isObjectOrNull(value)) {
    const record = /* SAFETY: asserted as JsonObject. */ value as JsonObject;
    if (record.kind === "bundleRef" && isRuntimeString(record.ref)) {
      const entry = bundleStore?.entries[record.ref];
      if (entry) {
        return {
          ...entry,
          path: isRuntimeString(record.path) ? record.path : entry.path,
          encoding: entry.encoding,
          sha256: entry.sha256,
          size: entry.size,
        };
      }
    }

    const next: JsonObject = {};
    const nestedStore = readDiffBundleStore(record.bundleStore) ?? bundleStore;
    for (const [key, child] of Object.entries(record)) {
      if (key === "bundleStore") {
        continue;
      }
      next[key] = resolveContentReferencesImpl(child, nestedStore);
    }
    return next;
  }
  return /* SAFETY: asserted as JsonValue. */ value as JsonValue;
}

function shouldInlineContent(bytes: Buffer): boolean {
  return !bytes.includes(0) && bytes.length <= INLINE_MAX_BYTES;
}
