import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  isObjectOrNull,
  isRuntimeBoolean,
  isRuntimeFunction,
  isRuntimeNumber,
  isRuntimeString,
  isRuntimeSymbol
} from "./chunk-2XO6535U.js";

// src/domain/StructuredResult.ts
var StructuredResult = class {
  command;
  data;
  constructor(command, data) {
    this.command = command;
    this.data = data;
  }
};
function structured(command, data) {
  return new StructuredResult(command, data);
}

// src/util/streamingJsonHash.ts
import { createHash } from "node:crypto";
var CHUNK_SIZE = 64 * 1024;
var LazyJsonArray = class {
  items;
  project;
  /**
   * When set, each element is dropped from `items` as soon as it is emitted, so
   * the source it was projected from becomes collectible while the rest of the
   * array is still being written. Without this, deferring projection to emit
   * time pins every source element until the last byte is out, which measured
   * worse than the eager array this class replaced. Only the caller that owns
   * the array outright may set it, and the array may then be emitted once.
   */
  drain;
  consumed = false;
  constructor(items, project, drain = false) {
    this.items = /* SAFETY: asserted as (T | undefined)[]. */
    items;
    this.project = project;
    this.drain = drain;
  }
  /**
   * Marks a draining array as spent. Emitting one twice would silently produce
   * an array of nulls, so the second attempt fails loudly instead.
   */
  beginEmit() {
    if (!this.drain) {
      return;
    }
    if (this.consumed) {
      throw new Error("LazyJsonArray with drain enabled cannot be emitted twice");
    }
    this.consumed = true;
  }
  /**
   * Fallback for `JSON.stringify` and any other non-streaming consumer. It
   * materializes, which is exactly what the streaming path exists to avoid, so
   * it is correctness insurance rather than an intended route.
   */
  toJSON() {
    this.beginEmit();
    return this.items.map((item) => this.project(
      /* SAFETY: asserted as T. */
      item
    ));
  }
};
function* escapeStringBody(text) {
  let runStart = 0;
  for (let index = 0; index < text.length; index += 1) {
    const codeUnit = text.charCodeAt(index);
    if (codeUnit >= 32 && codeUnit !== 34 && codeUnit !== 92 && (codeUnit < 55296 || codeUnit > 57343)) {
      continue;
    }
    const nextCodeUnit = text.charCodeAt(index + 1);
    if (codeUnit >= 55296 && codeUnit <= 56319 && nextCodeUnit >= 56320 && nextCodeUnit <= 57343) {
      index += 1;
      continue;
    }
    if (index > runStart) {
      yield text.slice(runStart, index);
    }
    if (codeUnit === 34) {
      yield '\\"';
    } else if (codeUnit === 92) {
      yield "\\\\";
    } else if (codeUnit === 8) {
      yield "\\b";
    } else if (codeUnit === 12) {
      yield "\\f";
    } else if (codeUnit === 10) {
      yield "\\n";
    } else if (codeUnit === 13) {
      yield "\\r";
    } else if (codeUnit === 9) {
      yield "\\t";
    } else if (codeUnit < 32) {
      yield `\\u00${codeUnit.toString(16).padStart(2, "0")}`;
    } else {
      yield `\\u${codeUnit.toString(16).padStart(4, "0")}`;
    }
    runStart = index + 1;
  }
  if (text.length > runStart) {
    yield text.slice(runStart);
  }
}
function* emitJsonString(text) {
  yield '"';
  yield* escapeStringBody(text);
  yield '"';
}
function resolveJsonValue(value) {
  if (isObjectOrNull(value) && value !== null) {
    const toJson = (
      /* SAFETY: asserted as { toJSON?: unknown }. */
      value.toJSON
    );
    if (isRuntimeFunction(toJson)) {
      return resolveJsonValue(toJson.call(value));
    }
  }
  return (
    /* SAFETY: asserted as JsonEmitValue. */
    value
  );
}
function canEmitJsonValue(value, context) {
  if (value instanceof LazyJsonArray) {
    return true;
  }
  const resolvedValue = resolveJsonValue(value);
  if (resolvedValue === null) {
    return true;
  }
  if (isRuntimeString(resolvedValue) || isRuntimeNumber(resolvedValue) || isRuntimeBoolean(resolvedValue) || isObjectOrNull(resolvedValue)) {
    return true;
  }
  if (resolvedValue === void 0 || isRuntimeFunction(resolvedValue) || isRuntimeSymbol(resolvedValue)) {
    return context === "top" || context === "array";
  }
  return false;
}
function* emitJsonValue(value, context) {
  if (value instanceof LazyJsonArray) {
    value.beginEmit();
    yield "[";
    for (let index = 0; index < value.items.length; index += 1) {
      if (index > 0) {
        yield ",";
      }
      const element = value.project(
        /* SAFETY: asserted as never. */
        value.items[index]
      );
      if (value.drain) {
        value.items[index] = void 0;
      }
      if (element instanceof LazyJsonArray) {
        yield* emitJsonValue(element, "array");
      } else {
        const encoded = JSON.stringify(element);
        yield encoded === void 0 ? "null" : encoded;
      }
    }
    yield "]";
    return;
  }
  const resolvedValue = resolveJsonValue(value);
  if (resolvedValue === null) {
    yield "null";
    return;
  }
  if (isRuntimeString(resolvedValue)) {
    yield* emitJsonString(resolvedValue);
    return;
  }
  if (isRuntimeNumber(resolvedValue)) {
    yield Number.isFinite(resolvedValue) ? String(resolvedValue) : "null";
    return;
  }
  if (isRuntimeBoolean(resolvedValue)) {
    yield resolvedValue ? "true" : "false";
    return;
  }
  if (resolvedValue === void 0 || isRuntimeFunction(resolvedValue) || isRuntimeSymbol(resolvedValue)) {
    yield context === "top" ? "undefined" : "null";
    return;
  }
  if (isObjectOrNull(resolvedValue)) {
    if (Array.isArray(resolvedValue)) {
      yield "[";
      for (let index = 0; index < resolvedValue.length; index += 1) {
        if (index > 0) {
          yield ",";
        }
        const element = resolvedValue[index];
        if (canEmitJsonValue(element, "array")) {
          yield* emitJsonValue(element, "array");
        } else {
          yield "null";
        }
      }
      yield "]";
      return;
    }
    yield "{";
    const keys = Object.keys(
      /* SAFETY: asserted as JsonObject. */
      resolvedValue
    );
    let hasWrittenProperty = false;
    for (const key of keys) {
      const propertyValue = (
        /* SAFETY: asserted as JsonObject. */
        resolvedValue[key]
      );
      if (!canEmitJsonValue(propertyValue, "object")) {
        continue;
      }
      if (hasWrittenProperty) {
        yield ",";
      }
      yield* emitJsonString(key);
      yield ":";
      yield* emitJsonValue(propertyValue, "object");
      hasWrittenProperty = true;
    }
    yield "}";
  }
}
function* chunkJsonFragments(source) {
  let buffer = "";
  for (const piece of source) {
    buffer += piece;
    if (buffer.length < CHUNK_SIZE) {
      continue;
    }
    let offset = 0;
    while (buffer.length - offset >= CHUNK_SIZE) {
      let end = offset + CHUNK_SIZE;
      if (end < buffer.length) {
        const lead = buffer.charCodeAt(end - 1);
        const trail = buffer.charCodeAt(end);
        if (lead >= 55296 && lead <= 56319 && trail >= 56320 && trail <= 57343) {
          end += 1;
        }
      }
      yield buffer.slice(offset, end);
      offset = end;
    }
    buffer = buffer.slice(offset);
  }
  if (buffer.length > 0) {
    yield buffer;
  }
}
function jsonFragments(value) {
  return chunkJsonFragments(emitJsonValue(value, "top"));
}
function createStreamingStringFieldHasher(field) {
  const hash = createHash("sha256");
  let buffer = "";
  let digested = false;
  let result = "";
  const append = (piece) => {
    buffer += piece;
    if (buffer.length < CHUNK_SIZE) {
      return;
    }
    let offset = 0;
    while (buffer.length - offset >= CHUNK_SIZE) {
      let end = offset + CHUNK_SIZE;
      if (end < buffer.length) {
        const lead = buffer.charCodeAt(end - 1);
        const trail = buffer.charCodeAt(end);
        if (lead >= 55296 && lead <= 56319 && trail >= 56320 && trail <= 57343) {
          end += 1;
        }
      }
      hash.update(buffer.slice(offset, end));
      offset = end;
    }
    buffer = buffer.slice(offset);
  };
  append("{");
  for (const piece of emitJsonString(field)) {
    append(piece);
  }
  append(":");
  append('"');
  return {
    push(chunk) {
      for (const piece of escapeStringBody(chunk)) {
        append(piece);
      }
    },
    digest() {
      if (!digested) {
        append('"');
        append("}");
        if (buffer.length > 0) {
          hash.update(buffer);
          buffer = "";
        }
        result = hash.digest("hex");
        digested = true;
      }
      return result;
    }
  };
}

// src/formatters/index.ts
var SCHEMA_VERSION = 2;
function elapsedMs() {
  return Math.round(performance.now());
}
function buildSuccessEnvelopePayload(command, data, meta) {
  const payload = {
    ok: true,
    command,
    schemaVersion: SCHEMA_VERSION,
    timingMs: elapsedMs(),
    data: (
      /* SAFETY: asserted as JsonValue. */
      data
    )
  };
  if (meta !== void 0) {
    payload.meta = /* SAFETY: asserted as JsonValue. */
    meta;
  }
  return payload;
}
function successEnvelope(command, data, meta) {
  return JSON.stringify(buildSuccessEnvelopePayload(command, data, meta)) + "\n";
}
function* successEnvelopeFragments(command, data, meta) {
  yield* jsonFragments(buildSuccessEnvelopePayload(command, data, meta));
  yield "\n";
}
function formatResult(rs, meta) {
  return successEnvelope(rs.command, resultSetData(rs), meta);
}
function resultSetData(rs) {
  return rs.records.map((rec) => {
    const obj = {};
    for (const f of rec.fields) {
      if (Object.prototype.hasOwnProperty.call(obj, f.tag)) {
        const existing = obj[f.tag];
        if (Array.isArray(existing)) {
          existing.push(f.value ?? null);
        } else {
          obj[f.tag] = [existing ?? null, f.value ?? null];
        }
      } else {
        obj[f.tag] = f.value;
      }
    }
    return obj;
  });
}
function formatStructured(result, meta) {
  return successEnvelope(result.command, result.data, meta);
}
function structuredFragments(result, meta) {
  return successEnvelopeFragments(result.command, result.data, meta);
}
function resultOrStructuredFragments(result, meta) {
  return result instanceof StructuredResult ? successEnvelopeFragments(result.command, result.data, meta) : successEnvelopeFragments(result.command, resultSetData(result), meta);
}
function addStructuredErrorDetails(payload, details) {
  if (details?.missingParameter !== void 0) {
    payload.missingParameter = details.missingParameter;
  }
  if (details?.schema !== void 0) {
    payload.schema = details.schema;
  }
  if (details?.help !== void 0) {
    payload.help = details.help;
  }
  return payload;
}
function formatErrorJson(command, error, details) {
  const envelope = {
    ok: false,
    command,
    schemaVersion: SCHEMA_VERSION,
    timingMs: elapsedMs(),
    error: error.sdMessage,
    hint: error.hint
  };
  if (error.detail !== void 0) {
    envelope.detail = /* SAFETY: asserted as JsonValue. */
    error.detail;
  }
  const payload = addStructuredErrorDetails(envelope, details);
  return JSON.stringify(payload) + "\n";
}
function formatRawError(command, message, hint, details) {
  const payload = addStructuredErrorDetails(
    { ok: false, command, schemaVersion: SCHEMA_VERSION, timingMs: elapsedMs(), error: message, hint },
    details
  );
  return JSON.stringify(payload) + "\n";
}

export {
  StructuredResult,
  structured,
  LazyJsonArray,
  createStreamingStringFieldHasher,
  SCHEMA_VERSION,
  successEnvelope,
  formatResult,
  formatStructured,
  structuredFragments,
  resultOrStructuredFragments,
  formatErrorJson,
  formatRawError
};
