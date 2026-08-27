import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { streamingHashJson } from "../../src/util/streamingJsonHash.js";

function referenceHashJson<TUnparsed>(value: TUnparsed): string {
  return createHash("sha256").update(JSON.stringify(value)).digest("hex");
}

describe("streaming json hash", () => {
  it("reproduces hashJson byte-for-byte across representative inputs", () => {
    const cases = /* SAFETY: asserted as Array<[string, unknown]>. */ [
      [
        "git porcelain stdout",
        {
          stdout:
            "# branch.oid 0123456789abcdef0123456789abcdef01234567\u0000# branch.ab +1 -2\u00001 .M N... path\u0000? path/with unicode and a backslash and an embedded double quote",
        },
      ],
      [
        "soda state token",
        {
          pending: [["cl", "action", "path", "type", true]],
          conflicts: [["path", ["cls"]]],
          caseCollisions: [["path", "dirtyPath"]],
          shelves: 0,
          stream: "default",
          remoteBranch: "",
          prSourceRef: "",
          prTargetRef: "",
          prLastSeenRemoteTip: "",
          blockedSubmit: [],
        },
      ],
      [
        "snapshot token",
        {
          head: "0123456789abcdef0123456789abcdef01234567",
          gitState: "0123456789abcdef0123456789abcdef01234567",
          sodaState: "0123456789abcdef0123456789abcdef01234567",
        },
      ],
      ["empty string", ""],
      ["empty object", {}],
      ["empty array", []],
      ["nested arrays", [1, [true, [null, ["x", { y: 2 }]]]]],
      ["null", null],
      ["true", true],
      ["false", false],
      ["zero", 0],
      ["negative one", -1],
      ["large integer", 1e21],
      ["double quote string", 'string with "quote"'],
      ["backslash string", "string with \\ backslash"],
      ["newline string", "string with newline\n"],
      ["tab string", "string with tab\t"],
      ["control chars", "\u0000\u0001\u001f"],
      ["emoji string", "😀"],
      ["8mb string", "x".repeat(8 * 1024 * 1024)],
      ["lone surrogate", "lead \uD83D and trail \uDE00 alone"],
      ["array holes and undefined", [1, undefined, 3]],
      ["object with undefined value", { a: 1, b: undefined, c: 3 }],
    ] as Array<[string, unknown]>;

    for (const [label, input] of cases) {
      void label;
      assert.equal(
        streamingHashJson(input),
        referenceHashJson(input),
        "AssertionError: streamingHashJson(...) does not equal referenceHashJson(...) - actual is the empty-sentinel '' versus the expected 64-hex sha256 of JSON.stringify(input).",
      );
    }
  });

  it("keeps surrogate pairs intact across hash flush boundaries", () => {
    for (let pad = 65500; pad <= 65600; pad += 1) {
      const s = "x".repeat(pad) + "\u{1F600}" + "y";
      assert.equal(
        streamingHashJson(s),
        referenceHashJson(s),
        "AssertionError: streamingHashJson(...) does not equal referenceHashJson(...) - actual is the empty-sentinel '' versus the expected 64-hex sha256 of JSON.stringify(input).",
      );
      assert.equal(
        streamingHashJson({ stdout: s }),
        referenceHashJson({ stdout: s }),
        "AssertionError: streamingHashJson(...) does not equal referenceHashJson(...) - actual is the empty-sentinel '' versus the expected 64-hex sha256 of JSON.stringify(input).",
      );
    }
  });
});
