// JSON-only contract for the meta commands. Every sd command emits a JSON
// envelope; there is no human/text output and no opt-out flag. doctor and update
// historically defaulted to human output, which broke the contract.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

describe("meta commands are JSON-only", () => {
  it("sd doctor emits the shared { ok, command, data } envelope", async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const res = await r.runSdRaw(["doctor"]);
      const parsed = JSON.parse(res.stdout);
      assert.equal(parsed.ok, true, "doctor envelope ok");
      assert.equal(parsed.command, "doctor", "doctor envelope command");
      assert.ok(Array.isArray(parsed.data), "doctor envelope data is an array");
    } finally {
      r.destroy();
    }
  });

  it("sd doctor --text surfaces a JSON error envelope (no human opt-out)", async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const res = await r.runSdRaw(["doctor", "--text"]);
      assert.notEqual(res.status, 0, "--text is no longer a valid flag");
      const js = /* SAFETY: asserted as { ok: boolean; error: string }. */ JSON.parse(res.stdout) as { ok: boolean; error: string };
      assert.equal(js.ok, false);
      assert.match(js.error, /unknown option|--text/i);
      assert.equal(res.stderr, "", "parse errors are JSON on stdout, not text on stderr");
    } finally {
      r.destroy();
    }
  });

  it("stamps schemaVersion and timingMs on every envelope (success, structured, raw, and both error paths)", async () => {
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
        const env = /* SAFETY: asserted as { schemaVersion?: unknown; timingMs?: unknown }. */ JSON.parse(res.stdout) as { schemaVersion?: unknown; timingMs?: unknown };
        assert.equal(env.schemaVersion, 2, `schemaVersion must be 2 on: ${res.stdout.slice(0, 80)}`);
        assert.equal(runtimeTypeName(env.timingMs), "number", `timingMs must be a number on: ${res.stdout.slice(0, 80)}`);
      }
    } finally {
      r.destroy();
    }
  });

  it("sd assign and sd status --bogus emit JSON error envelopes on stdout without stderr", async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const assign = await r.runSdRaw(["assign"]);
      assert.notEqual(assign.status, 0, "assign should fail");
      const parsedAssign = /* SAFETY: asserted as { ok: boolean; command: string; error?: string }. */ JSON.parse(assign.stdout) as { ok: boolean; command: string; error?: string };
      assert.equal(parsedAssign.ok, false);
      assert.equal(parsedAssign.command, "assign");
      assert.equal(assign.stderr, "", "assign errors are JSON on stdout, not text on stderr");
      assert.equal(runtimeTypeName(parsedAssign.error), "string");

      const status = await r.runSdRaw(["status", "--bogus"]);
      assert.notEqual(status.status, 0, "status should fail");
      const parsedStatus = /* SAFETY: asserted as { ok: boolean; command: string; schema?: string; help?: string; }. */ JSON.parse(status.stdout) as { ok: boolean; command: string; schema?: string; help?: string; };
      assert.equal(parsedStatus.ok, false);
      assert.equal(parsedStatus.command, "status");
      assert.equal(status.stderr, "", "status parse errors are JSON on stdout, not text on stderr");
      const statusPointer = parsedStatus.schema ?? parsedStatus.help ?? "";
      assert.match(statusPointer, /schema|help/i);
    } finally {
      r.destroy();
    }
  });

  it("nested subcommand parse errors emit JSON error envelopes on stdout without stderr", async () => {
    // A parse error on a nested subcommand (shelf restore) must funnel through
    // the JSON envelope path, not commander's default handler that hard-calls
    // process.exit and bypasses the envelope. Guards the recursive exitOverride.
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const res = await r.runSdRaw(["shelf", "restore", "--bogus"]);
      assert.notEqual(res.status, 0, "a nested subcommand parse error should fail");
      const parsed = /* SAFETY: asserted as { ok: boolean; error?: string }. */ JSON.parse(res.stdout) as { ok: boolean; error?: string };
      assert.equal(parsed.ok, false, "nested parse errors surface an error envelope");
      assert.match(parsed.error ?? "", /unknown option|--bogus/i);
      assert.equal(res.stderr, "", "nested parse errors are JSON on stdout, not text on stderr");
    } finally {
      r.destroy();
    }
  });

  it("sd -V stays a text exception", async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n", "c1"]] });
    try {
      const res = await r.runSdRaw(["-V"]);
      assert.equal(res.status, 0, "-V should succeed");
      assert.match(res.stdout + res.stderr, /sd v/i, "version output is human text");
    } finally {
      r.destroy();
    }
  });
});
