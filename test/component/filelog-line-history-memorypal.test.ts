import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

interface ErrorPayload {
  error?: string;
}

async function runLineHistory(r: TestRepo, args: string[]): Promise<{
  status: number;
  error: string;
}> {
  const out = await r.runSdRaw(["filelog", ...args]);
  const payload = /* SAFETY: asserted as the standard error envelope. */ JSON.parse(out.stdout) as ErrorPayload;
  return { status: out.status, error: payload.error ?? "" };
}

describe("sd filelog line history on MemoryPal", () => {
  it("fails loudly instead of returning ordinary file history", async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "initial"]] });
    try {
      const result = await runLineHistory(r, ["-l", "1,2", "a.txt"]);

      assert.deepEqual(
        {
          status: result.status,
          unsupported: result.error.includes("not supported by the in-memory PAL"),
        },
        { status: 1, unsupported: true },
      );
    } finally {
      r.destroy();
    }
  });

  it("rejects malformed, reversed, and conflicting ranges before the PAL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "initial"]] });
    try {
      const malformed = await runLineHistory(r, ["-l", "1-2", "a.txt"]);
      const reversed = await runLineHistory(r, ["-l", "2,1", "a.txt"]);
      const conflicting = await runLineHistory(r, ["-s", "one", "-l", "1,2", "a.txt"]);

      assert.deepEqual(
        { malformed, reversed, conflicting },
        {
          malformed: {
            status: 1,
            error: "soda: -l requires a one-based inclusive range in start,end form.",
          },
          reversed: {
            status: 1,
            error: "soda: -l range start must not exceed range end.",
          },
          conflicting: {
            status: 1,
            error: "soda: -s and -l cannot be used together.",
          },
        },
      );
    } finally {
      r.destroy();
    }
  });

  it("requires one literal tracked file and a positive max count", async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "initial"], ["b.txt", "one\ntwo\n", "initial b"]] });
    try {
      const multiple = await runLineHistory(r, ["-l", "1,2", "a.txt", "b.txt"]);
      const missing = await runLineHistory(r, ["-l", "1,2", "missing.txt"]);
      const max = await runLineHistory(r, ["-l", "1,2", "-m", "0", "a.txt"]);

      assert.deepEqual(
        { multiple, missing, max },
        {
          multiple: {
            status: 1,
            error: "soda: -l requires exactly one file.",
          },
          missing: {
            status: 1,
            error: "soda: -l requires one literal file tracked at HEAD: missing.txt.",
          },
          max: {
            status: 1,
            error: "soda: -m requires a positive integer with -l.",
          },
        },
      );
    } finally {
      r.destroy();
    }
  });
});
