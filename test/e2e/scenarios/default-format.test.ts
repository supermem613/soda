// Phase 6 guards: soda's DEFAULT output format is JSON (agentic-first).
//
// The rest of the e2e suite asserts the human-readable text contract via the
// harness `runSd` helper, which appends `--text`. These tests deliberately use
// `runSdRaw` (no injection) to pin the REAL default and to prove the `--text`
// bypass still yields SD-style text.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface JsonEnvelope {
  ok: boolean;
  command: string;
  data: Array<Record<string, string | number | boolean>>;
}

describe("default output format / JSON is the default", () => {
  it("status emits a JSON envelope with a branch summary by default", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const js = JSON.parse(r.runSdRaw(["status"]).stdout) as JsonEnvelope;
      assert.equal(js.ok, true);
      assert.equal(js.command, "status");
      const summary = js.data.find((d) => d.kind === "branch");
      assert.ok(summary, "expected a branch summary record");
      assert.equal(summary.branch, "main");
    } finally {
      r.destroy();
    }
  });

  it("opened emits a kind-discriminated changelist+file JSON stream by default", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      r.open("edit", ["a.txt"]);
      const js = JSON.parse(r.runSdRaw(["opened"]).stdout) as JsonEnvelope;
      assert.equal(js.ok, true);
      assert.equal(js.command, "opened");
      // opened groups files under their CL: a changelist header record then
      // its file records, discriminated by `kind`.
      const kinds = js.data.map((d) => d.kind);
      assert.ok(kinds.includes("changelist"), `expected a changelist record: ${JSON.stringify(js.data)}`);
      assert.ok(kinds.includes("file"), `expected a file record: ${JSON.stringify(js.data)}`);
    } finally {
      r.destroy();
    }
  });

  it("a SodaError surfaces as a JSON error envelope by default", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSdRaw(["submit", "-d", "nothing"]);
      assert.notEqual(out.status, 0);
      const js = JSON.parse(out.stdout) as { ok: boolean; command: string; error: string };
      assert.equal(js.ok, false);
      assert.equal(js.command, "submit");
      assert.ok(typeof js.error === "string" && js.error.length > 0);
    } finally {
      r.destroy();
    }
  });

  it("--text opts back into SD-style text output", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSdRaw(["--text", "status"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /On branch/);
      assert.doesNotMatch(out.stdout, /^\{"ok":/);
    } finally {
      r.destroy();
    }
  });
});
