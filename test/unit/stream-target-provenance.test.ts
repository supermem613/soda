import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import type { Stream } from "../../src/domain/types.js";
import { readStreams, updateStreamPrBinding } from "../../src/workspace/streams.js";

type StreamWithTargetSource = Stream & {
  pr?: NonNullable<Stream["pr"]> & { targetSource?: string };
};

describe("stream target provenance", () => {
  it("preserves explicit review targets and records default provenance", () => {
    const explicitStream = /* SAFETY: asserted as StreamWithTargetSource. */ {
      name: "review",
      createdAt: "2024-01-01T00:00:00.000Z",
      pr: {
        targetRef: "refs/heads/topic",
        targetSource: "explicit",
        sourceRef: "refs/heads/old",
      },
    } as StreamWithTargetSource;

    updateStreamPrBinding(explicitStream, "review", "main", "tip-1");

    assert.equal(
      explicitStream.pr?.targetRef,
      "refs/heads/topic",
      "explicit target stays topic and default target source is repo-default",
    );
    assert.equal(explicitStream.pr?.targetSource, "explicit");
    assert.equal(explicitStream.pr?.sourceRef, "refs/heads/review");

    const defaultStream = /* SAFETY: asserted as StreamWithTargetSource. */ {
      name: "default-target",
      createdAt: "2024-01-01T00:00:00.000Z",
    } as StreamWithTargetSource;

    updateStreamPrBinding(defaultStream, "review", "main", "tip-2");

    assert.equal(defaultStream.pr?.targetRef, "refs/heads/main");
    assert.equal(defaultStream.pr?.targetSource, "repo-default");
  });

  it("keeps missing provenance compatible", () => {
    const workspaceDir = mkdtempSync(path.join(tmpdir(), "sd-stream-target-source-"));
    try {
      writeFileSync(
        path.join(workspaceDir, "streams.json"),
        JSON.stringify({
          schemaVersion: 4,
          streams: {
            review: {
              createdAt: "2024-01-01T00:00:00.000Z",
              pr: {
                targetRef: "refs/heads/main",
                sourceRef: "refs/heads/review",
              },
            },
          },
          current: { main: "review" },
        }),
        "utf8",
      );

      const missingProvenance = readStreams(workspaceDir);
      assert.equal(missingProvenance.streams.review.pr?.targetSource, undefined);
    } finally {
      rmSync(workspaceDir, { recursive: true, force: true });
    }
  });

  it("unknown target provenance degrades without losing the target", () => {
    const workspaceDir = mkdtempSync(path.join(tmpdir(), "sd-stream-target-source-"));
    try {
      writeFileSync(
        path.join(workspaceDir, "streams.json"),
        JSON.stringify({
          schemaVersion: 4,
          streams: {
            review: {
              createdAt: "2024-01-01T00:00:00.000Z",
              pr: {
                targetRef: "refs/heads/topic",
                targetSource: "future-provider",
                sourceRef: "refs/heads/review",
              },
            },
          },
          current: { main: "review" },
        }),
        "utf8",
      );

      const streams = readStreams(workspaceDir);
      assert.equal(streams.streams.review.pr?.targetRef, "refs/heads/topic");
      assert.equal(streams.streams.review.pr?.targetSource, undefined);
    } finally {
      rmSync(workspaceDir, { recursive: true, force: true });
    }
  });
});
