// soda is JSON-ONLY: every command emits a JSON envelope, and there is no
// human/text output format. These tests pin that contract: the success
// envelope, the kind-discriminated streams, and the JSON error envelope.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface JsonEnvelope {
  ok: boolean;
  command: string;
  data: Array<Record<string, string | number | boolean>>;
}

describe("output format / JSON is the only format", () => {
  it("status emits a JSON envelope with a branch summary", { skip: skipAll }, () => {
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

  it("opened emits a kind-discriminated changelist+file JSON stream", { skip: skipAll }, () => {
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

  it("a SodaError surfaces as a JSON error envelope", { skip: skipAll }, () => {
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

  it("a removed format flag like --text surfaces as a JSON error envelope", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSdRaw(["--text", "status"]);
      assert.notEqual(out.status, 0, "--text is no longer a valid flag");
      const js = JSON.parse(out.stdout) as { ok: boolean; error: string };
      assert.equal(js.ok, false);
      assert.match(js.error, /unknown option|--text/i);
      assert.equal(out.stderr, "", "parse errors are JSON on stdout, not human text on stderr");
    } finally {
      r.destroy();
    }
  });

  it("the removed prompt command surfaces as a shared command error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const out = r.runSdRaw(["prompt"]);
      assert.notEqual(out.status, 0);
      const js = JSON.parse(out.stdout) as { ok: boolean; error: string };
      assert.equal(js.ok, false);
      assert.match(js.error, /unknown command|prompt/i);
    } finally {
      r.destroy();
    }
  });
});
