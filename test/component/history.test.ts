import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { listSubmittedHistory } from "../../src/commands/history.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

interface HistoryCommit {
  sha?: string;
  subject?: string;
}

interface HistoryStream {
  name?: string;
  current?: boolean;
  ahead?: number;
  commits?: HistoryCommit[];
}

interface SubmittedTailEntry {
  cl?: string;
  date?: string;
  user?: string;
  description?: string;
}

interface HistoryPayload {
  command: string;
  data: {
    streams: HistoryStream[];
    submitted: SubmittedTailEntry[];
  };
}

describe("history", () => {
  it("combines smartlog streams and a bounded submitted tail in one payload", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      await r.open("edit", ["a.txt"], { content: "1\n" });
      await r.runSd(["submit", "-d", "first"]);
      await r.open("edit", ["a.txt"], { content: "2\n" });
      await r.runSd(["submit", "-d", "second"]);

      const out = await r.runSdRaw(["history", "-m", "2"]);
      assert.equal(out.status, 0, out.stderr);
      const payload = /* SAFETY: asserted as HistoryPayload. */ JSON.parse(out.stdout) as HistoryPayload;
      assert.equal(payload.command, "history");
      assert.ok(Array.isArray(payload.data.streams));
      assert.ok(Array.isArray(payload.data.submitted));
      assert.equal(payload.data.submitted.length, 2);
      assert.equal(payload.data.submitted[0].description, "second");
      assert.equal(payload.data.submitted[1].description, "first");
      assert.ok(payload.data.streams.some((stream) => stream.name === "feature-x"));
      assert.equal("view" in payload.data, false, "history payload should not contain a view field");
    } finally {
      r.destroy();
    }
  });

  it("exposes a reusable submitted-history helper returning ordered {cl,date,user,description}", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "1\n" });
      await r.runSd(["submit", "-d", "first"]);
      await r.open("edit", ["a.txt"], { content: "2\n" });
      await r.runSd(["submit", "-d", "second"]);

      const rows = listSubmittedHistory(r.cwd, 2);
      assert.equal(rows.length, 2, "helper returns the bounded submitted tail");
      assert.equal(rows[0].description, "second", "newest commit is first");
      assert.equal(rows[1].description, "first");
      for (const row of rows) {
        assert.equal(runtimeTypeName(row.cl), "string");
        assert.equal(runtimeTypeName(row.date), "string");
        assert.equal(runtimeTypeName(row.user), "string");
        assert.equal(runtimeTypeName(row.description), "string");
      }
    } finally {
      r.destroy();
    }
  });
});
