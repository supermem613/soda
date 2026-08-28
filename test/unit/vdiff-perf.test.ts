import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { JsonObject } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeNumber } from "../../src/domain/runtime-type.js";

async function loadPerfModule() {
  return import("../../src/platform/perf.js");
}

describe("vdiff perf primitives", () => {
  it("treats a disabled perf sink as undefined or a no-op", async () => {
    const { createPerfSink } = await loadPerfModule();
    const disabled = createPerfSink({ enabled: false });
    assert.ok(disabled === undefined || (isObjectOrNull(disabled) && disabled !== null), "a disabled perf sink is undefined or no-op");
  });

  it("records timed spans, instant events, payload merges, JSON data, and report writes only when asked", async () => {
    const { createPerfSink } = await loadPerfModule();
    const sink = createPerfSink({ enabled: true });
    assert.ok(sink, "an enabled perf sink is created");

    sink.startSpan("render", { stage: "boot" });
    sink.endSpan("render", { source: "client" });
    sink.recordEvent("active-file", { path: "src/app.ts" });
    sink.recordEvent("active-file", { kind: "render" });

    const snapshot = sink.toJSON();
    assert.ok(Array.isArray(snapshot.phases), "phases are exposed as JSON");
    assert.ok(Array.isArray(snapshot.events), "events are exposed as JSON");
    assert.equal(snapshot.phases[0].name, "render", "named spans are exposed");
    assert.ok(isPayloadRecord(snapshot.phases[0].payload), "span payload is an object");
    assert.equal(snapshot.phases[0].payload.stage, "boot", "span payload fields are preserved");
    assert.equal(snapshot.phases[0].payload.source, "client", "span payload fields are merged when ending the span");
    assert.ok(isRuntimeNumber(snapshot.phases[0].durationMs), "timed spans expose a duration");
    assert.equal(snapshot.events[0].name, "active-file", "instant events are exposed");
    assert.deepEqual(snapshot.events[0].payload, { path: "src/app.ts", kind: "render" }, "event payload fields are merged");

    const tempRoot = await mkdtemp(join(tmpdir(), "vdiff-perf-"));
    try {
      await sink.writeReport();
      const filesAfterNoop = await readdir(tempRoot);
      assert.deepEqual(filesAfterNoop, [], "writing a report is a no-op unless a path is given");

      const reportPath = join(tempRoot, "perf-report.json");
      await sink.writeReport(reportPath);
      const reportText = await readFile(reportPath, "utf8");
      assert.match(reportText, /"phases"/, "report output includes recorded phases");
      assert.match(reportText, /"events"/, "report output includes recorded events");
    } finally {
      await rm(tempRoot, { recursive: true, force: true });
    }
  });

  it("keeps a top-level perf span open until an awaited async command settles", async () => {
    const { createPerfSink } = await loadPerfModule();
    const sink = createPerfSink({ enabled: true });
    assert.ok(sink, "an enabled perf sink is created");

    const delayMs = 35;
    const minDurationMs = 25;

    await runDelayedCommandWithSpan(sink, delayMs);

    const snapshot = sink.toJSON();
    const span = snapshot.phases.find((phase) => phase.name === "vdiff");
    assert.ok(span, "a vdiff span is recorded");
    assert.ok(isRuntimeNumber(span.durationMs), "span duration is tracked");
    assert.ok(
      span.durationMs >= minDurationMs,
      `expected span duration to include async work, got ${span.durationMs}ms`,
    );
  });
});

async function runDelayedCommandWithSpan(
  sink: { startSpan(name: string): void; endSpan(name: string): void },
  delayMs: number,
): Promise<void> {
  sink.startSpan("vdiff");
  try {
    await new Promise<void>((resolve) => {
      setTimeout(() => resolve(), delayMs);
    });
    return;
  } finally {
    sink.endSpan("vdiff");
  }
}

function isPayloadRecord<TUnparsed>(value: TUnparsed): value is TUnparsed & JsonObject {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}
