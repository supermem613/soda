import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { blameRenderedContent, parsePorcelainBlame, type BlamePorcelainCall } from "../../src/vdiff/blame.js";

function buildPorcelainRecord(commit: string, finalLine: number, summary: string, lineText: string): string[] {
  return [
    `${commit} ${Math.max(1, finalLine - 1)} ${finalLine}`,
    "author Alice",
    "author-mail <alice@example.com>",
    "author-time 1700000000",
    "author-tz +0000",
    `summary ${summary}`,
    "filename foo.txt",
    `\t${lineText}`,
  ];
}

describe("vdiff blame parser", () => {
  it("parses a porcelain blame entry", () => {
    const porcelain = [
      "0123456789abcdef0123456789abcdef01234567 1 1 1",
      "author Alice",
      "author-mail <alice@example.com>",
      "author-time 1700000000",
      "author-tz +0000",
      "summary initial",
      "filename foo.txt",
      "\tfirst line",
    ].join("\n");

    const records = parsePorcelainBlame(porcelain);
    assert.deepEqual(records, [
      {
        line: 1,
        commit: "0123456789abcdef0123456789abcdef01234567",
        author: "Alice",
        email: "alice@example.com",
        date: "1700000000",
        summary: "initial",
        synthetic: false,
        allZero: false,
        commitToCl: "0123456789abcdef0123456789abcdef01234567",
      },
    ]);
  });

  it("detects synthetic all-zero blame lines", () => {
    const porcelain = [
      "0000000000000000000000000000000000000000 1 1 1",
      "author ",
      "author-mail <>",
      "author-time 0",
      "author-tz +0000",
      "summary synthetic",
      "filename foo.txt",
      "\tline",
    ].join("\n");

    const [record] = parsePorcelainBlame(porcelain);
    assert.equal(record.synthetic, true);
    assert.equal(record.allZero, true);
    assert.equal(record.commitToCl, "0000000000000000000000000000000000000000");
  });

  it("handles repeated porcelain groups", () => {
    const commit = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const group = [
      ...buildPorcelainRecord(commit, 1, "group", "alpha"),
      ...buildPorcelainRecord(commit, 2, "group", "beta"),
      ...buildPorcelainRecord(commit, 3, "group", "gamma"),
      ...buildPorcelainRecord(commit, 4, "group", "delta"),
    ];

    const porcelain = [
      `${commit} 1 1 4`,
      ...group.slice(1, 8),
      `${commit} 2 2`,
      ...group.slice(9, 16),
      `${commit} 3 3`,
      ...group.slice(17, 24),
      `${commit} 4 4`,
      ...group.slice(25, 32),
    ].join("\n");

    const records = parsePorcelainBlame(porcelain);
    assert.deepEqual(records.map((record) => record.line), [1, 2, 3, 4]);
    assert.equal(records[0].commit, commit);
    assert.equal(records[0].summary, "group");
    assert.equal(records[3].summary, "group");
  });

  it("passes the wrapper argument shape to the blame runner", () => {
    const calls: BlamePorcelainCall[] = [];
    const runner = (call: BlamePorcelainCall) => {
      calls.push(call);
      return { status: 0, stdout: "", stderr: "" };
    };

    const records = blameRenderedContent("line 1\nline 2\n", {
      cwd: "/tmp/repo",
      repoRelPath: "src/foo.txt",
      runner,
    });

    assert.deepEqual(records, []);
    assert.equal(calls.length, 1);
    assert.equal(calls[0].cwd, "/tmp/repo");
    assert.equal(calls[0].content, "line 1\nline 2\n");
    assert.equal(calls[0].repoRelPath, "src/foo.txt");
  });
});
