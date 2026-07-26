import { createHash, type Hash } from "node:crypto";

const HASH_CHUNK_SIZE = 64 * 1024;

function updateHash(hash: Hash, text: string): void {
  if (text.length === 0) {
    return;
  }

  let offset = 0;
  while (offset < text.length) {
    const end = offset + HASH_CHUNK_SIZE;
    let nextEnd = end;

    // A hash.update() boundary must never fall between the halves of a surrogate pair,
    // because each half alone encodes to U+FFFD and silently changes the digest.
    if (nextEnd < text.length) {
      const lastCodeUnit = text.charCodeAt(nextEnd - 1);
      const nextCodeUnit = text.charCodeAt(nextEnd);
      const isValidPair =
        lastCodeUnit >= 0xd800 &&
        lastCodeUnit <= 0xdbff &&
        nextCodeUnit >= 0xdc00 &&
        nextCodeUnit <= 0xdfff;
      if (isValidPair) {
        nextEnd += 1;
      }
    }

    const next = text.slice(offset, nextEnd);
    hash.update(next);
    offset = nextEnd;
  }
}

function updateEscapedString(hash: Hash, text: string): void {
  let buffer = "";

  const flush = () => {
    if (buffer.length > 0) {
      updateHash(hash, buffer);
      buffer = "";
    }
  };

  const append = (fragment: string): void => {
    buffer += fragment;
    if (buffer.length >= HASH_CHUNK_SIZE) {
      flush();
    }
  };

  append('"');

  for (let index = 0; index < text.length; index += 1) {
    const codeUnit = text.charCodeAt(index);
    const nextCodeUnit = text.charCodeAt(index + 1);
    const isValidPair =
      codeUnit >= 0xd800 &&
      codeUnit <= 0xdbff &&
      nextCodeUnit >= 0xdc00 &&
      nextCodeUnit <= 0xdfff;

    if (isValidPair) {
      // A hash.update() boundary must never fall between the halves of a surrogate pair,
      // because each half alone encodes to U+FFFD and silently changes the digest.
      append(text.slice(index, index + 2));
      index += 1;
      continue;
    }

    if (codeUnit === 0x22) {
      append('\\"');
    } else if (codeUnit === 0x5c) {
      append('\\\\');
    } else if (codeUnit === 0x08) {
      append("\\b");
    } else if (codeUnit === 0x0c) {
      append("\\f");
    } else if (codeUnit === 0x0a) {
      append("\\n");
    } else if (codeUnit === 0x0d) {
      append("\\r");
    } else if (codeUnit === 0x09) {
      append("\\t");
    } else if (codeUnit < 0x20) {
      append(`\\u00${codeUnit.toString(16).padStart(2, "0")}`);
    } else if (codeUnit >= 0xd800 && codeUnit <= 0xdfff) {
      append(`\\u${codeUnit.toString(16).padStart(4, "0")}`);
    } else {
      append(text[index]);
    }
  }

  append('"');
  flush();
}

function resolveJsonValue(value: unknown): unknown {
  if (typeof value === "object" && value !== null) {
    const toJson = (value as { toJSON?: unknown }).toJSON;
    if (typeof toJson === "function") {
      return resolveJsonValue(toJson.call(value));
    }
  }

  return value;
}

function canEmitJsonValue(value: unknown, context: "top" | "array" | "object"): boolean {
  const resolvedValue = resolveJsonValue(value);

  if (resolvedValue === null) {
    return true;
  }

  switch (typeof resolvedValue) {
    case "string":
    case "number":
    case "boolean":
    case "object":
      return true;
    case "undefined":
      return context === "top" || context === "array";
    case "function":
    case "symbol":
      return context === "top" || context === "array";
    default:
      return false;
  }
}

function emitJsonValue(value: unknown, hash: Hash, context: "top" | "array" | "object"): boolean {
  const resolvedValue = resolveJsonValue(value);

  if (resolvedValue === null) {
    updateHash(hash, "null");
    return true;
  }

  switch (typeof resolvedValue) {
    case "string":
      updateEscapedString(hash, resolvedValue);
      return true;
    case "number":
      if (!Number.isFinite(resolvedValue)) {
        updateHash(hash, "null");
      } else {
        updateHash(hash, String(resolvedValue));
      }
      return true;
    case "boolean":
      updateHash(hash, resolvedValue ? "true" : "false");
      return true;
    case "undefined":
      if (context === "top") {
        updateHash(hash, "undefined");
      } else if (context === "array") {
        updateHash(hash, "null");
      } else {
        return false;
      }
      return true;
    case "function":
    case "symbol":
      if (context === "top") {
        updateHash(hash, "undefined");
      } else if (context === "array") {
        updateHash(hash, "null");
      } else {
        return false;
      }
      return true;
    case "object": {
      if (Array.isArray(resolvedValue)) {
        updateHash(hash, "[");
        for (let index = 0; index < resolvedValue.length; index += 1) {
          if (index > 0) {
            updateHash(hash, ",");
          }
          const element = resolvedValue[index];
          if (!emitJsonValue(element, hash, "array")) {
            updateHash(hash, "null");
          }
        }
        updateHash(hash, "]");
        return true;
      }

      updateHash(hash, "{");
      const entries = Object.keys(resolvedValue as Record<string, unknown>);
      let hasWrittenProperty = false;
      for (let index = 0; index < entries.length; index += 1) {
        const key = entries[index];
        const propertyValue = (resolvedValue as Record<string, unknown>)[key];
        if (!canEmitJsonValue(propertyValue, "object")) {
          continue;
        }
        if (hasWrittenProperty) {
          updateHash(hash, ",");
        }
        updateEscapedString(hash, key);
        updateHash(hash, ":");
        emitJsonValue(propertyValue, hash, "object");
        hasWrittenProperty = true;
      }
      updateHash(hash, "}");
      return true;
    }
    default:
      return false;
  }
}

export function streamingHashJson(value: unknown): string {
  const hash = createHash("sha256");
  emitJsonValue(value, hash, "top");
  return hash.digest("hex");
}
