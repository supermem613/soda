// E2E scenarios for `sd stream` — Phase A, slice 1. Streams are hidden,
// auto-named lines of work (jj bookmarks / Sapling stacks). This slice is
// sidecar-only: it manages the .sd/streams.json registry and the current
// stream pointer. It does NOT yet move HEAD or rewire submit (slice 2).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface StreamRecord {
  name: string;
  current: boolean;
}

function streams(r: TestRepo): StreamRecord[] {
  const out = r.runSdRaw(["stream"]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { command: string; data: StreamRecord[] };
  assert.equal(payload.command, "stream");
  return payload.data;
}

describe("stream / list", () => {
  it("lists a default stream marked current on a fresh repo", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const list = streams(r);
      const def = list.find((s) => s.name === "default");
      assert.ok(def, "a default stream exists");
      assert.equal(def!.current, true, "default is the current stream on a fresh repo");
    } finally {
      r.destroy();
    }
  });
});

describe("stream / create + switch", () => {
  it("creates a named stream and makes it current", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      const created = r.runSd(["stream", "feature-x"]);
      assert.equal(created.status, 0, created.stderr);

      const list = streams(r);
      const fx = list.find((s) => s.name === "feature-x");
      assert.ok(fx, "the new stream is listed");
      assert.equal(fx!.current, true, "the new stream is current");
      assert.equal(list.find((s) => s.name === "default")!.current, false, "default is no longer current");
    } finally {
      r.destroy();
    }
  });

  it("switching to an existing stream does not duplicate it", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      r.runSd(["stream", "feature-x"]); // create + switch
      r.runSd(["stream", "default"]); // switch back
      const back = streams(r);
      assert.equal(back.find((s) => s.name === "default")!.current, true, "switched back to default");

      r.runSd(["stream", "feature-x"]); // switch to existing
      const list = streams(r);
      assert.equal(list.filter((s) => s.name === "feature-x").length, 1, "no duplicate stream entry");
      assert.equal(list.find((s) => s.name === "feature-x")!.current, true, "current again");
    } finally {
      r.destroy();
    }
  });
});
