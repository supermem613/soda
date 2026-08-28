import assert from "node:assert/strict";
import { test } from "node:test";
import { PassThrough } from "node:stream";
import { handleReviewMcpMessage, runReviewMcpStdio } from "../../src/review/mcp.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

type ReviewMcpOptions = { session: string; state: string };

test("review MCP initialize advertises tools capability", async () => {
  const response = await handleReviewMcpMessage({
    jsonrpc: "2.0",
    id: 0,
    method: "initialize",
    params: { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "copilot", version: "1" } },
  });

  assert.equal(response.jsonrpc, "2.0");
  assert.equal(response.id, 0);
  assert.equal(response.result && "protocolVersion" in response.result ? response.result.protocolVersion : "", "2024-11-05");
  // SAFETY: the initialize result discriminant establishes the serverInfo shape.
  const serverInfo = response.result && "serverInfo" in response.result
    ? response.result.serverInfo as { name?: string; version?: string }
    : undefined;
  assert.equal(serverInfo?.name, "sd-review");
  assert.equal(isRuntimeString(serverInfo?.version), true);
  assert.ok(serverInfo?.version && serverInfo.version.length > 0);
});

test("review MCP ping returns an empty result", async () => {
  const response = await handleReviewMcpMessage({
    jsonrpc: "2.0",
    id: 9,
    method: "ping",
  });

  assert.equal(response.id, 9);
  assert.deepEqual(response.result, {});
  assert.equal(response.error, undefined);
});

test("review MCP lists the review control-plane tools", async () => {
  const response = await handleReviewMcpMessage({
    jsonrpc: "2.0",
    id: 1,
    method: "tools/list",
  });

  assert.equal(response.jsonrpc, "2.0");
  assert.equal(response.id, 1);
  const names = (response.result?.tools ?? []).map((tool: { name: string }) => tool.name);
  for (const name of [
    "review_list",
    "review_inbox",
    "review_show",
    "review_claim",
    "review_reply",
    "review_resolve",
    "review_note",
    "review_navigate",
    "review_release",
    "review_abandon",
  ]) {
    assert.ok(names.includes(name), `tools/list must include ${name}`);
  }
});

test("review MCP tools/call review_inbox forwards to the review inbox verb", async () => {
  const calls: Array<{ verb: string; target: string | undefined; options: ReviewMcpOptions }> = [];
  const response = await handleReviewMcpMessage(
    {
      jsonrpc: "2.0",
      id: 2,
      method: "tools/call",
      params: {
        name: "review_inbox",
        arguments: { session: "vdiff-worker-12088", state: "waiting" },
      },
    },
    {
      runReview: (verb, target, options) => {
        if (!isRuntimeString(options.session) || !isRuntimeString(options.state)) {
          throw new Error("review_inbox options must include session and state strings");
        }
        const forwardedOptions: ReviewMcpOptions = {
          session: options.session,
          state: options.state,
        };
        calls.push({ verb, target, options: forwardedOptions });
        return { sessionId: String(target ?? ""), tasks: [] };
      },
    },
  );

  assert.deepEqual(calls, [
    { verb: "inbox", target: "vdiff-worker-12088", options: { session: "vdiff-worker-12088", state: "waiting" } },
  ]);
  assert.equal(response.id, 2);
  const text = response.result?.content?.[0]?.text ?? "";
  assert.match(text, /vdiff-worker-12088/);
});

test("review MCP stdio answers initialize over newline-delimited JSON-RPC", async () => {
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const chunks: Buffer[] = [];
  stdout.on("data", (chunk) => chunks.push(Buffer.from(chunk)));

  const running = runReviewMcpStdio({ stdin, stdout });
  stdin.write(`${JSON.stringify({
    jsonrpc: "2.0",
    id: 0,
    method: "initialize",
    params: { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "copilot", version: "1" } },
  })}\n`);
  stdin.end();
  await running;

  const line = Buffer.concat(chunks).toString("utf8").split("\n").find((entry) => entry.trim());
  assert.ok(line, "stdio must emit a newline-delimited JSON-RPC line");
  // SAFETY: the emitted line is the initialize response produced by the stdio server.
  const parsed = JSON.parse(line) as {
    id?: unknown;
    result?: { protocolVersion?: string; serverInfo?: { name?: string; version?: string } };
  };
  assert.equal(parsed.id, 0);
  assert.equal(parsed.result?.protocolVersion, "2024-11-05");
  assert.equal(parsed.result?.serverInfo?.name, "sd-review");
  assert.equal(isRuntimeString(parsed.result?.serverInfo?.version), true);
  assert.ok(parsed.result?.serverInfo?.version && parsed.result.serverInfo.version.length > 0);
});

test("review MCP stdio answers tools/list over Content-Length frames", async () => {
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const chunks: Buffer[] = [];
  stdout.on("data", (chunk) => chunks.push(Buffer.from(chunk)));

  const running = runReviewMcpStdio({ stdin, stdout });
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }), "utf8");
  stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
  stdin.write(body);
  stdin.end();
  await running;

  const text = Buffer.concat(chunks).toString("utf8");
  const line = text.split("\n").find((entry) => entry.includes("review_inbox"));
  assert.ok(line, "tools/list must emit a newline-delimited JSON-RPC line that lists review_inbox");
  // SAFETY: the emitted line is the tools/list response produced by the stdio server.
  const parsed = JSON.parse(line.replace(/\r$/, "")) as { result?: { tools?: Array<{ name: string }> } };
  const names = (parsed.result?.tools ?? []).map((tool) => tool.name);
  assert.ok(names.includes("review_inbox"));
});
