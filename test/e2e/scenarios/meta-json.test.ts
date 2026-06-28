// JSON-only contract for the meta commands. Every sd command emits a JSON
// envelope; there is no human/text output and no opt-out flag. doctor and update
// historically defaulted to human output, which broke the contract.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("meta commands are JSON-only", () => {
  it("sd doctor emits the shared { ok, command, data } envelope", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const res = await r.runSdRaw(["doctor"]);
      const parsed = JSON.parse(res.stdout);
      assert.equal(parsed.ok, true, "doctor envelope ok");
      assert.equal(parsed.command, "doctor", "doctor envelope command");
      assert.ok(Array.isArray(parsed.data), "doctor envelope data is an array of checks");
      const node = parsed.data.find((c: { name: string }) => c.name === "node");
      assert.ok(node, "node check present");
      assert.equal(typeof node.ok, "boolean");
    } finally {
      r.destroy();
    }
  });

  it("sd doctor --text surfaces a JSON error envelope (no human opt-out)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const res = await r.runSdRaw(["doctor", "--text"]);
      assert.notEqual(res.status, 0, "--text is no longer a valid flag");
      const js = JSON.parse(res.stdout) as { ok: boolean; error: string };
      assert.equal(js.ok, false);
      assert.match(js.error, /unknown option|--text/i);
      assert.equal(res.stderr, "", "parse errors are JSON on stdout, not text on stderr");
    } finally {
      r.destroy();
    }
  });

  it("stamps schemaVersion and timingMs on every envelope (success, structured, raw, and both error paths)", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      // One case per emit site so a future missed site cannot pass silently:
      // formatResult (doctor), formatStructured (status), the raw schema
      // emitter, the commander parse-error emitter (--text), and the
      // SodaError emitter formatErrorJson (diff on an unopened file).
      const cases = [
        await r.runSdRaw(["doctor"]),
        await r.runSdRaw(["status"]),
        await r.runSdRaw(["schema"]),
        await r.runSdRaw(["doctor", "--text"]),
        await r.runSdRaw(["diff", "missing.txt"]),
      ];
      for (const res of cases) {
        const env = JSON.parse(res.stdout) as { schemaVersion?: unknown; timingMs?: unknown };
        assert.equal(env.schemaVersion, 2, `schemaVersion must be 2 on: ${res.stdout.slice(0, 80)}`);
        assert.equal(typeof env.timingMs, "number", `timingMs must be a number on: ${res.stdout.slice(0, 80)}`);
      }
    } finally {
      r.destroy();
    }
  });
});
