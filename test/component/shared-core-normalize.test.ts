import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";
import { createBundleStore, resolveContentReferences } from "../../src/diff/bundleStore.js";
import { expandVdiffRecords } from "../../src/vdiff/expandDiff.js";
import { renderVdiffHtml } from "../../src/vdiff/html.js";
import { normalizeVdiffRecords } from "../../src/review/normalize.js";
import type { VdiffRecord } from "../../src/review/records.js";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeBoolean, isRuntimeNumber, isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

const captureUrl = new URL("../fixtures/shared-core/diff-one.capture.json", import.meta.url);
const goldenUrl = new URL("../fixtures/shared-core/vdiff-html-render.golden.html", import.meta.url);

interface CapturedContent {
  kind: "inline" | "opaque";
  content: string;
  path: string;
  encoding: "utf8" | "base64";
  sha256: string;
  size: number;
}

function capturedContent<TUnparsed>(value: TUnparsed): CapturedContent {
  if (!value || !isObjectOrNull(value)) {
    throw new Error("captured content must be an object");
  }
  const record = /* SAFETY: asserted as JsonObject. */ value as JsonObject;
  if (
    (record.kind !== "inline" && record.kind !== "opaque")
    || !isRuntimeString(record.content)
    || !isRuntimeString(record.path)
    || (record.encoding !== "utf8" && record.encoding !== "base64")
    || !isRuntimeString(record.sha256)
    || !isRuntimeNumber(record.size)
  ) {
    throw new Error("captured content has an invalid shape");
  }
  return {
    kind: record.kind,
    content: record.content,
    path: record.path,
    encoding: record.encoding,
    sha256: record.sha256,
    size: record.size,
  };
}

type ReadCaptureResultContract = {
  records: VdiffRecord[];
  renderRecords: VdiffRecord[];
  store: ReturnType<typeof createBundleStore>;
  };
function readCapture(): ReadCaptureResultContract {
  type AssertionContract = { data: VdiffRecord[] };
const capture = /* SAFETY: asserted as AssertionContract. */ JSON.parse(readFileSync(captureUrl, "utf8")) as AssertionContract;
  const records = structuredClone(capture.data);
  const store = createBundleStore();
  const file = records.find((record) => record.kind === "file");
  assert.ok(file);
  for (const field of ["orig", "changed"] as const) {
    const entry = capturedContent(file[field]);
    const ref = `oracle:${field}`;
    store.entries[ref] = entry;
    file[field] = {
      kind: "bundleRef",
      ref,
      path: entry.path,
      encoding: entry.encoding,
      sha256: entry.sha256,
      size: entry.size,
    };
  }
  return { records, renderRecords: capture.data, store };
}

function contentValue<TUnparsed>(value: TUnparsed): object | string | number | boolean | bigint | symbol | null | undefined {
  if (!value || !isObjectOrNull(value) || !("content" in value)) {
    return undefined;
  }
  const content = value.content;
  if (content === null || content === undefined) {
    return content;
  }
  if (isRuntimeString(content) || isRuntimeNumber(content) || isRuntimeBoolean(content)) {
    return content;
  }
  if (isObjectOrNull(content)) {
    return content;
  }
  return undefined;
}

test(
  "shared core normalization > normalizeVdiffRecords matches resolveContentReferences then expandVdiffRecords on the frozen capture",
  () => {
    const { records, renderRecords, store } = readCapture();
    const reference = expandVdiffRecords(resolveContentReferences(records, store));
    const normalized = normalizeVdiffRecords(records, store);
    const rendered = renderVdiffHtml(renderRecords);
    const golden = readFileSync(goldenUrl);

    assert.equal(Buffer.from(rendered, "utf8").equals(golden), true);
    assert.deepStrictEqual(normalized, reference);

    for (const [index, record] of reference.entries()) {
      if (record.kind !== "file") {
        continue;
      }
      for (const field of ["orig", "changed"] as const) {
        const expectedContent = contentValue(record[field]);
        if (!isRuntimeString(expectedContent)) {
          continue;
        }
        const actualContent = contentValue(normalized[index][field]);
        assert.equal(runtimeTypeName(actualContent), "string");
      }
    }
  },
);
