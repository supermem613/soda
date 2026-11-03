import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { forEachFilteredBlob } from "../../src/git/plumbing.js";
import { requireGitBackend, type GitBackend } from "../../src/platform/proc.js";
import { installStubGitBackend } from "../support/testBackend.js";

const firstOid = "1111111111111111111111111111111111111111";
const secondOid = "2222222222222222222222222222222222222222";
const otherOid = "3333333333333333333333333333333333333333";
const identityAttributes = ["filter", "ident", "text", "eol", "working-tree-encoding", "crlf"] as const;

function streamingBackend(
  chunks: readonly Buffer[],
  checkRequest: (args: string[], stdin: Buffer | undefined) => void = () => {},
): GitBackend {
  return {
    run: (args, opts) => {
      assert.deepEqual(args, ["check-attr", "-z", "--stdin", ...identityAttributes]);
      const stdin = Buffer.isBuffer(opts.stdin) ? opts.stdin.toString("utf8") : "";
      assert.ok(stdin.endsWith("\0"));
      const paths = stdin.slice(0, -1).split("\0");
      const stdout = paths
        .flatMap((repoRelPath) =>
          identityAttributes.map((attribute) =>
            [repoRelPath, attribute, attribute === "eol" ? "lf" : "unspecified"].join("\0") + "\0",
          ),
        )
        .join("");
      return { status: 0, stdout: Buffer.from(stdout, "utf8"), stderr: "" };
    },
    runStreamAsync: async (args, opts, onChunk) => {
      checkRequest(args, Buffer.isBuffer(opts.stdin) ? opts.stdin : undefined);
      for (const chunk of chunks) {
        onChunk(chunk);
      }
      return { status: 0, stderr: "" };
    },
    readHead: () => ({ sha: null, ref: null }),
  };
}

describe("forEachFilteredBlob", () => {
  it("parses fragmented binary and empty records in order for repeated oids", async () => {
    const entries = [
      { oid: firstOid, path: "first.txt" },
      { oid: firstOid, path: "second.txt" },
      { oid: secondOid, path: "third.txt" },
    ] as const;
    const firstBody = Buffer.from([0x00, 0xff, 0x0a]);
    const thirdBody = Buffer.from([0x41, 0x00]);
    const fixture = Buffer.concat([
      Buffer.from(`${firstOid} blob 3\n`, "ascii"),
      firstBody,
      Buffer.from(`\n${firstOid} blob 0\n\n${secondOid} blob 2\n`, "ascii"),
      thirdBody,
      Buffer.from("\n", "ascii"),
    ]);
    const chunks: Buffer[] = [];
    for (let offset = 0; offset < fixture.length; offset += 1) {
      chunks.push(fixture.subarray(offset, offset + 1));
    }

    const previous = requireGitBackend();
    installStubGitBackend(
      streamingBackend(chunks, (args, stdin) => {
        assert.deepEqual(args, ["cat-file", "--batch", "--filters"]);
        assert.deepEqual(
          stdin,
          Buffer.from(`${firstOid} first.txt\n${firstOid} second.txt\n${secondOid} third.txt\n`, "utf8"),
        );
      }),
    );
    try {
      const received: Array<{ oid: string; path: string; bytes: Buffer }> = [];
      await forEachFilteredBlob(entries, "repo", (entry, bytes) => {
        received.push({ oid: entry.oid, path: entry.path, bytes });
      });
      assert.equal(received.length, 3);
      assert.deepEqual(received, [
        { oid: firstOid, path: "first.txt", bytes: firstBody },
        { oid: firstOid, path: "second.txt", bytes: Buffer.alloc(0) },
        { oid: secondOid, path: "third.txt", bytes: thirdBody },
      ]);
    } finally {
      installStubGitBackend(previous);
    }
  });

  it("rejects a response whose object id does not match the request", async () => {
    const previous = requireGitBackend();
    installStubGitBackend(streamingBackend([Buffer.from(`${otherOid} blob 1\nX\n`, "ascii")]));
    try {
      await assert.rejects(
        forEachFilteredBlob([{ oid: firstOid, path: "wanted.txt" }], "repo", () => {}),
        {
          message: `git cat-file --batch --filters returned oid ${otherOid} for wanted.txt, expected ${firstOid}`,
        },
      );
    } finally {
      installStubGitBackend(previous);
    }
  });

  it("propagates consumer errors", async () => {
    const previous = requireGitBackend();
    installStubGitBackend(streamingBackend([Buffer.from(`${firstOid} blob 1\nX\n`, "ascii")]));
    try {
      await assert.rejects(
        forEachFilteredBlob([{ oid: firstOid, path: "file.txt" }], "repo", () => {
          throw new Error("consumer failed");
        }),
        { message: "consumer failed" },
      );
    } finally {
      installStubGitBackend(previous);
    }
  });

  for (const scenario of [
    { name: "native leading-whitespace fallback", cwd: "native-repo", path: " leading.txt", hasRepo: false },
    { name: "virtual backend fallback", cwd: "virtual-repo", path: "virtual.txt", hasRepo: true },
  ]) {
    it(`rejects a non-blob before the callback on the ${scenario.name}`, async () => {
      const commitBody = Buffer.from("tree 4444444444444444444444444444444444444444\n\ncommit body\n", "utf8");
      const previous = requireGitBackend();
      const backend: GitBackend = {
        run: () => {
          throw new Error("unexpected synchronous git run");
        },
        runAsync: async (args) => {
          if (args[0] === "cat-file" && args[1] === "-t") {
            assert.deepEqual(args, ["cat-file", "-t", firstOid]);
            return { status: 0, stdout: Buffer.from("commit\n", "utf8"), stderr: "" };
          }
          if (args[0] === "cat-file" && args[1] === "--filters") {
            assert.deepEqual(args, ["cat-file", "--filters", `--path=${scenario.path}`, firstOid]);
            return { status: 0, stdout: commitBody, stderr: "" };
          }
          throw new Error(`unexpected git request: ${args.join(" ")}`);
        },
        readHead: () => ({ sha: null, ref: null }),
        hasRepo: (repoRoot) => repoRoot === scenario.cwd && scenario.hasRepo,
      };
      installStubGitBackend(backend);
      try {
        await assert.rejects(
          forEachFilteredBlob([{ oid: firstOid, path: scenario.path }], scenario.cwd, () => {
            throw new Error("non-blob callback invoked");
          }),
          {
            message: `git cat-file --filters returned non-blob object ${firstOid} for ${scenario.path}: commit`,
          },
        );
      } finally {
        installStubGitBackend(previous);
      }
    });
  }
});
