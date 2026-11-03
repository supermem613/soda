import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import path from "node:path";
import { z } from "zod";
import { RealSdRepo, type RealSdResult } from "../../support/realSdRepo.js";
import { testGitBackend } from "../../support/testBackend.js";
import { mutateStreams } from "../../../src/workspace/streams.js";

const setupEnvelopeSchema = z.object({ ok: z.literal(true), command: z.string() }).passthrough();
const importedTipsSchema = z.tuple([
  z.string().regex(/^[0-9a-f]{40,64}$/),
  z.string().regex(/^[0-9a-f]{40,64}$/),
]);
const mergeRecordsSchema = z.array(
  z.object({
    status: z.string().optional(),
    conflicts: z.number().optional(),
  }),
);

function setupEnvelope(output: RealSdResult, command: string): z.infer<typeof setupEnvelopeSchema> {
  if (output.status !== 0) {
    throw new Error(`setup: ${command} failed: ${output.stderr || output.stdout}`);
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(output.stdout);
  } catch {
    throw new Error(`setup: ${command} returned invalid JSON: ${output.stdout}`);
  }
  const envelope = setupEnvelopeSchema.safeParse(parsed);
  if (!envelope.success || envelope.data.command !== command) {
    throw new Error(`setup: ${command} returned an unexpected envelope: ${output.stdout}`);
  }
  return envelope.data;
}

function requireGitSuccess(output: RealSdResult, detail: string): void {
  if (output.status !== 0) {
    throw new Error(`setup: ${detail} failed: ${output.stderr || output.stdout}`);
  }
}

function appendFastImportData(parts: string[], value: string): void {
  parts.push(`data ${Buffer.byteLength(value, "utf8")}\n`, value);
}

describe("filtered merge materialization", () => {
  it("streams one filtered batch for clean paths in a conflicted merge", async () => {
    let repo: RealSdRepo | undefined;
    let filteredBatchCalls: string[][] = [];
    try {
      try {
        repo = new RealSdRepo({ seed: "plain" });
        await repo.adopt();

        const baseSha = repo.headSha();
        const parts: string[] = [
          "commit refs/sd/streams/base\n",
          "mark :1\n",
          "author Contract Card <contract@example.com> 0 +0000\n",
          "committer Contract Card <contract@example.com> 0 +0000\n",
        ];
        appendFastImportData(parts, "filtered batch base\n");
        parts.push(`from ${baseSha}\n`);
        for (const [file, content] of [
          [".gitattributes", "*.txt text eol=lf\n"],
          ["conf.txt", "base-conf\n"],
          ["first.txt", "base-first\n"],
          ["second.txt", "base-second\n"],
        ]) {
          parts.push(`M 100644 inline ${file}\n`);
          appendFastImportData(parts, content);
        }

        parts.push(
          "commit refs/sd/streams/target\n",
          "mark :2\n",
          "author Contract Card <contract@example.com> 0 +0000\n",
          "committer Contract Card <contract@example.com> 0 +0000\n",
        );
        appendFastImportData(parts, "filtered batch target\n");
        parts.push("from :1\n", "M 100644 inline conf.txt\n");
        appendFastImportData(parts, "default-conf\n");

        parts.push(
          "commit refs/sd/streams/incoming\n",
          "mark :3\n",
          "author Contract Card <contract@example.com> 0 +0000\n",
          "committer Contract Card <contract@example.com> 0 +0000\n",
        );
        appendFastImportData(parts, "filtered batch incoming\n");
        parts.push(
          "from :1\n",
          "M 100644 inline conf.txt\n",
        );
        appendFastImportData(parts, "incoming-conf\n");
        parts.push("M 100644 inline first.txt\n");
        appendFastImportData(parts, "incoming-first\n");
        parts.push("M 100644 inline second.txt\n");
        appendFastImportData(parts, "incoming-second\n");
        parts.push("get-mark :2\n", "get-mark :3\n", "done\n");

        const fastImport = repo.git(["-c", `core.hooksPath=${repo.home}`, "fast-import", "--quiet"], {
          input: Buffer.from(parts.join(""), "utf8"),
        });
        requireGitSuccess(fastImport, "fast-import filtered merge graph");
        const [targetTip, incomingTip] = importedTipsSchema.parse(fastImport.stdout.trim().split(/\r?\n/));

        const createdAt = new Date(0).toISOString();
        await mutateStreams(path.join(repo.cwd, ".sd"), (streams) => {
          streams.streams.target = { name: "target", tip: targetTip, createdAt };
          streams.streams.incoming = { name: "incoming", tip: incomingTip, createdAt };
        });

        setupEnvelope(await repo.runSd(["stream", "switch", "target"]), "stream");

        testGitBackend.drainCalls();
        const mergeOutput = await repo.runSd(["merge", "incoming"]);
        const mergeCalls = testGitBackend.drainCalls();
        filteredBatchCalls = mergeCalls.filter(
          (args) => args[0] === "cat-file" && args.includes("--batch") && args.includes("--filters"),
        );

        const mergeEnvelope = setupEnvelope(mergeOutput, "merge");
        const mergeRecords = mergeRecordsSchema.parse(mergeEnvelope.data);
        const isConflicted = mergeRecords.some(
          (record) => record.status === "conflicted" && record.conflicts !== undefined && record.conflicts > 0,
        );
        if (!isConflicted) {
          throw new Error("setup: expected merge incoming to record a genuine conflict");
        }
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        throw new Error(message.startsWith("setup:") ? message : `setup: ${message}`);
      }

      assert.equal(
        filteredBatchCalls.length,
        1,
        "merge must stream one filtered batch for multiple clean files",
      );
    } finally {
      repo?.destroy();
    }
  });
});
