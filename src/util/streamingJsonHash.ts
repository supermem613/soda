import { createHash } from "node:crypto";
import type { JsonObject } from "../domain/json.js";
import {
  isObjectOrNull,
  isRuntimeBoolean,
  isRuntimeFunction,
  isRuntimeNumber,
  isRuntimeString,
  isRuntimeSymbol,
} from "../domain/runtime-type.js";

// Chunk size for both hashing and streamed output. It is a tradeoff: smaller
// chunks hold less transient memory, larger chunks mean fewer writes. Measured
// on a quarter-gigabyte envelope, raising this to 1MB made the run slower
// rather than faster, so it stays at the smaller value that also costs less
// transient memory.
const CHUNK_SIZE = 64 * 1024;

export type JsonEmitValue =
  | string
  | number
  | boolean
  | bigint
  | symbol
  | null
  | undefined
  | JsonEmitValue[]
  | { readonly [key: string]: JsonEmitValue };

/**
 * A JSON array whose elements are projected on demand. Emitting one of these
 * produces exactly the bytes of the equivalent materialized array, but only one
 * projected element exists at a time, so rendering a million-element derived
 * array costs nothing beyond the source it reads from.
 */
export class LazyJsonArray<T> {
  readonly items: (T | undefined)[];
  readonly project: (item: T) => JsonEmitValue;
  /**
   * When set, each element is dropped from `items` as soon as it is emitted, so
   * the source it was projected from becomes collectible while the rest of the
   * array is still being written. Without this, deferring projection to emit
   * time pins every source element until the last byte is out, which measured
   * worse than the eager array this class replaced. Only the caller that owns
   * the array outright may set it, and the array may then be emitted once.
   */
  readonly drain: boolean;
  private consumed = false;

  constructor(items: readonly T[], project: (item: T) => JsonEmitValue, drain = false) {
    this.items = /* SAFETY: asserted as (T | undefined)[]. */ items as (T | undefined)[];
    this.project = project;
    this.drain = drain;
  }

  /**
   * Marks a draining array as spent. Emitting one twice would silently produce
   * an array of nulls, so the second attempt fails loudly instead.
   */
  beginEmit(): void {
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
  toJSON(): unknown[] {
    this.beginEmit();
    return this.items.map((item) => this.project(/* SAFETY: asserted as T. */ item as T));
  }
}

/**
 * Yields `text` escaped as JSON string content, without the surrounding quotes.
 *
 * Characters needing an escape are rare, so unescaped runs are yielded whole.
 * Emitting one character at a time built a rope node per input character, which
 * over a multi-hundred-megabyte git stream is tens of millions of allocations
 * and enough GC pressure to move peak memory.
 *
 * Invariant every consumer depends on: each yielded piece is surrogate-complete,
 * meaning it never ends on the lead half of a pair whose trail comes later. A
 * boundary that splits a pair encodes each half as U+FFFD, which silently
 * changes the bytes downstream.
 */
function* escapeStringBody(text: string): Generator<string> {
  let runStart = 0;
  for (let index = 0; index < text.length; index += 1) {
    const codeUnit = text.charCodeAt(index);
    if (codeUnit >= 0x20 && codeUnit !== 0x22 && codeUnit !== 0x5c && (codeUnit < 0xd800 || codeUnit > 0xdfff)) {
      continue;
    }

    const nextCodeUnit = text.charCodeAt(index + 1);
    if (codeUnit >= 0xd800 && codeUnit <= 0xdbff && nextCodeUnit >= 0xdc00 && nextCodeUnit <= 0xdfff) {
      // A whole pair needs no escape, so it stays inside the current run.
      index += 1;
      continue;
    }

    if (index > runStart) {
      yield text.slice(runStart, index);
    }

    if (codeUnit === 0x22) {
      yield '\\"';
    } else if (codeUnit === 0x5c) {
      yield "\\\\";
    } else if (codeUnit === 0x08) {
      yield "\\b";
    } else if (codeUnit === 0x0c) {
      yield "\\f";
    } else if (codeUnit === 0x0a) {
      yield "\\n";
    } else if (codeUnit === 0x0d) {
      yield "\\r";
    } else if (codeUnit === 0x09) {
      yield "\\t";
    } else if (codeUnit < 0x20) {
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

function* emitJsonString(text: string): Generator<string> {
  yield '"';
  yield* escapeStringBody(text);
  yield '"';
}

function resolveJsonValue<TUnparsed>(value: TUnparsed): JsonEmitValue {
  if (isObjectOrNull(value) && value !== null) {
    const toJson = (/* SAFETY: asserted as { toJSON?: unknown }. */ value as { toJSON?: unknown }).toJSON;
    if (isRuntimeFunction(toJson)) {
      return resolveJsonValue(toJson.call(value));
    }
  }

  return /* SAFETY: asserted as JsonEmitValue. */ value as JsonEmitValue;
}

function canEmitJsonValue<TUnparsed>(value: TUnparsed, context: "top" | "array" | "object"): boolean {
  if (value instanceof LazyJsonArray) {
    return true;
  }
  const resolvedValue = resolveJsonValue(value);

  if (resolvedValue === null) {
    return true;
  }

  if (
    isRuntimeString(resolvedValue) ||
    isRuntimeNumber(resolvedValue) ||
    isRuntimeBoolean(resolvedValue) ||
    isObjectOrNull(resolvedValue)
  ) {
    return true;
  }
  if (resolvedValue === undefined || isRuntimeFunction(resolvedValue) || isRuntimeSymbol(resolvedValue)) {
    return context === "top" || context === "array";
  }
  return false;
}

/**
 * Yields the exact pieces `JSON.stringify(value)` would produce, in emission
 * order. Pieces are unbounded in size individually; `chunkJsonFragments` bounds
 * them for a sink.
 */
function* emitJsonValue<TUnparsed>(value: TUnparsed, context: "top" | "array" | "object"): Generator<string> {
  // Checked before resolveJsonValue, because the toJSON fallback would
  // materialize the very array this type exists to avoid materializing.
  if (value instanceof LazyJsonArray) {
    value.beginEmit();
    yield "[";
    for (let index = 0; index < value.items.length; index += 1) {
      if (index > 0) {
        yield ",";
      }
      const element = value.project(/* SAFETY: asserted as never. */ value.items[index] as never);
      if (value.drain) {
        // Released before the element is even encoded, so the source object and
        // the strings only it referenced are collectible for the rest of the
        // emit rather than pinned until the closing bracket.
        value.items[index] = undefined;
      }
      // Native stringify per element, not the walker below. This is the hot
      // path: a worktree with a million pending files runs it a million times,
      // and hand-walking each record in JS measured about 70% slower end to end
      // than letting the engine do it. Correctness is free here because the
      // result is literally JSON.stringify output. A projection that returns a
      // LazyJsonArray would defeat that, so it falls back to the walker.
      if (element instanceof LazyJsonArray) {
        yield* emitJsonValue(element, "array");
      } else {
        const encoded = JSON.stringify(element);
        yield encoded === undefined ? "null" : encoded;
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
  if (resolvedValue === undefined || isRuntimeFunction(resolvedValue) || isRuntimeSymbol(resolvedValue)) {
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
    const keys = Object.keys(/* SAFETY: asserted as JsonObject. */ resolvedValue as JsonObject);
    let hasWrittenProperty = false;
    for (const key of keys) {
      const propertyValue = (/* SAFETY: asserted as JsonObject. */ resolvedValue as JsonObject)[key];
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

/**
 * Re-chunks a fragment stream to roughly CHUNK_SIZE characters. Chunk
 * boundaries never split a surrogate pair, so the concatenated UTF-8 bytes are
 * identical regardless of how the source split its pieces.
 */
function* chunkJsonFragments(source: Iterable<string>): Generator<string> {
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
        if (lead >= 0xd800 && lead <= 0xdbff && trail >= 0xdc00 && trail <= 0xdfff) {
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

/**
 * The exact bytes of `JSON.stringify(value)`, delivered in bounded chunks. A
 * consumer that applies backpressure between chunks never holds the whole
 * document, which is what keeps a status envelope for a million-entry worktree
 * off the heap.
 */
export function jsonFragments<TUnparsed>(value: TUnparsed): Iterable<string> {
  return chunkJsonFragments(emitJsonValue(value, "top"));
}

/**
 * sha256 of `JSON.stringify(value)` computed without materializing that string.
 * Byte-identical to hashing the stringified value directly.
 */
export function streamingHashJson<TUnparsed>(value: TUnparsed): string {
  const hash = createHash("sha256");
  for (const fragment of jsonFragments(value)) {
    hash.update(fragment);
  }
  return hash.digest("hex");
}

export interface StreamingStringFieldHasher {
  /** Appends more of the field value. Chunks must arrive as whole code points. */
  push(chunk: string): void;
  digest(): string;
}

/**
 * Incremental sha256 of `JSON.stringify({ [field]: value })` where `value` is a
 * single string delivered in chunks. This is how a freshness token over a
 * multi-hundred-megabyte git stream is computed without ever holding the stream
 * or its JSON encoding in memory.
 */
export function createStreamingStringFieldHasher(field: string): StreamingStringFieldHasher {
  const hash = createHash("sha256");
  let buffer = "";
  let digested = false;
  let result = "";

  const append = (piece: string): void => {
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
        if (lead >= 0xd800 && lead <= 0xdbff && trail >= 0xdc00 && trail <= 0xdfff) {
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
    push(chunk: string): void {
      for (const piece of escapeStringBody(chunk)) {
        append(piece);
      }
    },
    digest(): string {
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
    },
  };
}
